//! The local database: the replicated event log, the replicated latest-state
//! table, and the tables that never leave this machine.
//!
//! The file is encrypted with SQLCipher. The key is supplied by the caller,
//! who keeps it in the system keychain.

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::value::RawValue;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use wh_core::api::{LogDigest, Metrics, Rollup};
use wh_core::{Author, Clock, EphEntry, Event, MachineKey, GENESIS_PREV};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("{0}")]
    Core(#[from] wh_core::CoreError),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("cannot open the event log: wrong key or not a Wheelhouse database")]
    WrongKey,
}

type Result<T> = std::result::Result<T, StoreError>;

/// What happened to an event offered by a peer.
#[derive(Debug, PartialEq, Eq)]
pub enum Insert {
    Added,
    /// Already held, byte for byte.
    Duplicate,
    /// Not the next entry in its origin's log; ask again from our head.
    Gap,
    /// Fails verification, or contradicts an entry we already hold.
    Rejected(String),
}

pub struct Store {
    conn: Mutex<Connection>,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS events (
  origin TEXT NOT NULL,
  seq INTEGER NOT NULL,
  id TEXT NOT NULL UNIQUE,
  prev TEXT NOT NULL,
  author_kind TEXT NOT NULL,
  author_id TEXT NOT NULL,
  kind TEXT NOT NULL,
  payload TEXT NOT NULL,
  sig TEXT NOT NULL,
  hash TEXT NOT NULL,
  PRIMARY KEY (origin, seq)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS events_kind ON events (kind, id);
CREATE TABLE IF NOT EXISTS state (
  origin TEXT NOT NULL,
  key TEXT NOT NULL,
  hlc TEXT NOT NULL,
  value TEXT NOT NULL,
  sig TEXT NOT NULL,
  received_ms INTEGER NOT NULL,
  PRIMARY KEY (origin, key)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS meta (k TEXT PRIMARY KEY, v TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS metrics_raw (ts_ms INTEGER PRIMARY KEY, sample TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS metrics_rollup (ts_ms INTEGER PRIMARY KEY, cpu_pct REAL NOT NULL, mem_pct REAL NOT NULL);
";

fn row_to_event(r: &rusqlite::Row) -> rusqlite::Result<Event> {
    let payload: String = r.get(7)?;
    Ok(Event {
        origin: r.get(0)?,
        seq: r.get::<_, i64>(1)? as u64,
        id: r.get(2)?,
        prev: r.get(3)?,
        author: Author { kind: r.get(4)?, id: r.get(5)? },
        kind: r.get(6)?,
        payload: RawValue::from_string(payload).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(7, rusqlite::types::Type::Text, Box::new(e))
        })?,
        sig: r.get(8)?,
    })
}

const EVENT_COLS: &str = "origin, seq, id, prev, author_kind, author_id, kind, payload, sig";

impl Store {
    /// Open or create the database. `key_hex` is 64 hex chars; `None` opens
    /// an unencrypted database and is for tests only.
    pub fn open(path: &Path, key_hex: Option<&str>) -> Result<Self> {
        let conn = Connection::open(path)?;
        if let Some(k) = key_hex {
            conn.execute_batch(&format!("PRAGMA key = \"x'{k}'\";"))?;
        }
        // The first real read is where a wrong key shows up.
        if conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0)).is_err() {
            return Err(StoreError::WrongKey);
        }
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA busy_timeout = 5000;")?;
        conn.execute_batch(SCHEMA)?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    // ---- event log ----

    fn head_of(conn: &Connection, origin: &str) -> rusqlite::Result<Option<(u64, String, String)>> {
        conn.query_row(
            "SELECT seq, hash, id FROM events WHERE origin = ?1 ORDER BY seq DESC LIMIT 1",
            [origin],
            |r| Ok((r.get::<_, i64>(0)? as u64, r.get(1)?, r.get(2)?)),
        )
        .optional()
    }

    /// Last (seq, hash, id) held for an origin.
    pub fn head(&self, origin: &str) -> Result<Option<(u64, String, String)>> {
        Ok(Self::head_of(&self.conn.lock().unwrap(), origin)?)
    }

    fn insert_row(conn: &Connection, ev: &Event) -> rusqlite::Result<()> {
        conn.execute(
            "INSERT INTO events (origin, seq, id, prev, author_kind, author_id, kind, payload, sig, hash)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![ev.origin, ev.seq as i64, ev.id, ev.prev, ev.author.kind, ev.author.id, ev.kind, ev.payload.get(), ev.sig, ev.hash()],
        )?;
        Ok(())
    }

    /// Append an event to this machine's own log.
    pub fn append<P: serde::Serialize>(
        &self,
        key: &MachineKey,
        clock: &Clock,
        author: Author,
        kind: &str,
        payload: &P,
    ) -> Result<Event> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let head = Self::head_of(&tx, &key.machine_id())?;
        let (seq, prev) = match &head {
            Some((s, h, _)) => (s + 1, h.as_str()),
            None => (1, GENESIS_PREV),
        };
        let ev = Event::create(key, clock, seq, prev, author, kind, payload)?;
        Self::insert_row(&tx, &ev)?;
        tx.commit()?;
        Ok(ev)
    }

    /// Add an event received from a peer, if it is the next valid entry in
    /// its origin's chain. Membership is the caller's check.
    pub fn insert_remote(&self, ev: &Event) -> Result<Insert> {
        if let Err(e) = ev.verify() {
            return Ok(Insert::Rejected(e.to_string()));
        }
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let head = Self::head_of(&tx, &ev.origin)?;
        let (head_seq, head_hash, head_id) = match head {
            Some(h) => h,
            None => (0, GENESIS_PREV.to_string(), String::new()),
        };
        if ev.seq <= head_seq {
            let held: Option<String> = tx
                .query_row("SELECT hash FROM events WHERE origin = ?1 AND seq = ?2", params![ev.origin, ev.seq as i64], |r| r.get(0))
                .optional()?;
            return Ok(if held.as_deref() == Some(ev.hash().as_str()) {
                Insert::Duplicate
            } else {
                Insert::Rejected(format!("origin {} forked its log at seq {}", &ev.origin[..8], ev.seq))
            });
        }
        if ev.seq != head_seq + 1 {
            return Ok(Insert::Gap);
        }
        if ev.prev != head_hash {
            return Ok(Insert::Rejected("prev does not match our head".into()));
        }
        if ev.id <= head_id {
            return Ok(Insert::Rejected("id is not after the previous entry".into()));
        }
        Self::insert_row(&tx, ev)?;
        tx.commit()?;
        Ok(Insert::Added)
    }

    /// origin -> last seq held.
    pub fn vector(&self) -> Result<BTreeMap<String, u64>> {
        let conn = self.conn.lock().unwrap();
        let mut st = conn.prepare("SELECT origin, max(seq) FROM events GROUP BY origin")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Events of one origin after `seq`, oldest first.
    pub fn events_after(&self, origin: &str, seq: u64, limit: usize) -> Result<Vec<Event>> {
        let conn = self.conn.lock().unwrap();
        let mut st = conn.prepare(&format!(
            "SELECT {EVENT_COLS} FROM events WHERE origin = ?1 AND seq > ?2 ORDER BY seq LIMIT ?3"
        ))?;
        let rows = st.query_map(params![origin, seq as i64, limit as i64], row_to_event)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Events whose kind starts with `prefix`, in id order across the fleet.
    pub fn events_by_kind(&self, prefix: &str) -> Result<Vec<Event>> {
        let conn = self.conn.lock().unwrap();
        let mut st = conn.prepare(&format!(
            "SELECT {EVENT_COLS} FROM events WHERE kind >= ?1 AND kind < ?2 ORDER BY id"
        ))?;
        let hi = format!("{prefix}\u{10ffff}");
        let rows = st.query_map(params![prefix, hi], row_to_event)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Most recent events in id order (newest last), optionally by kind prefix.
    pub fn recent(&self, prefix: &str, limit: usize) -> Result<Vec<Event>> {
        let conn = self.conn.lock().unwrap();
        let mut st = conn.prepare(&format!(
            "SELECT {EVENT_COLS} FROM events WHERE kind >= ?1 AND kind < ?2 ORDER BY id DESC LIMIT ?3"
        ))?;
        let hi = format!("{prefix}\u{10ffff}");
        let rows = st.query_map(params![prefix, hi, limit as i64], row_to_event)?;
        let mut v: Vec<Event> = rows.collect::<rusqlite::Result<_>>()?;
        v.reverse();
        Ok(v)
    }

    pub fn count(&self) -> Result<u64> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row("SELECT count(*) FROM events", [], |r| r.get::<_, i64>(0))? as u64)
    }

    pub fn digest(&self) -> Result<LogDigest> {
        let conn = self.conn.lock().unwrap();
        let mut st = conn.prepare(
            "SELECT e.origin, e.seq, e.hash FROM events e
             JOIN (SELECT origin, max(seq) AS m FROM events GROUP BY origin) h
               ON h.origin = e.origin AND h.m = e.seq ORDER BY e.origin",
        )?;
        let mut heads = BTreeMap::new();
        let mut all = String::new();
        let mut events = 0;
        for row in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64, r.get::<_, String>(2)?)))? {
            let (origin, seq, hash) = row?;
            all.push_str(&format!("{origin}:{seq}:{hash}\n"));
            events += seq;
            heads.insert(origin, (seq, hash));
        }
        Ok(LogDigest { digest: wh_core::sha256_hex(all.as_bytes()), events, heads })
    }

    /// Re-verify every signature and chain link we hold. Returns the number
    /// of events checked, or the first break found.
    pub fn verify_all(&self) -> Result<std::result::Result<u64, String>> {
        let origins: Vec<String> = self.vector()?.into_keys().collect();
        let mut n = 0;
        for origin in origins {
            let (mut seq, mut prev, mut last_id) = (0u64, GENESIS_PREV.to_string(), String::new());
            loop {
                let batch = self.events_after(&origin, seq, 500)?;
                if batch.is_empty() {
                    break;
                }
                for ev in batch {
                    if let Err(e) = ev.verify() {
                        return Ok(Err(format!("{} seq {}: {e}", &origin[..8], ev.seq)));
                    }
                    if ev.seq != seq + 1 || ev.prev != prev || ev.id <= last_id {
                        return Ok(Err(format!("{} seq {}: chain broken", &origin[..8], ev.seq)));
                    }
                    seq = ev.seq;
                    prev = ev.hash();
                    last_id = ev.id;
                    n += 1;
                }
            }
        }
        Ok(Ok(n))
    }

    // ---- latest-state entries ----

    /// Store an entry if it is newer than the one we hold. Verification and
    /// membership are the caller's checks.
    pub fn state_put(&self, e: &EphEntry) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "INSERT INTO state (origin, key, hlc, value, sig, received_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (origin, key) DO UPDATE SET hlc = excluded.hlc, value = excluded.value,
               sig = excluded.sig, received_ms = excluded.received_ms
             WHERE excluded.hlc > state.hlc",
            params![e.origin, e.key, e.hlc, e.value.get(), e.sig, wh_core::now_ms() as i64],
        )?;
        Ok(n > 0)
    }

    /// "origin/key" -> hlc for every entry held.
    pub fn state_vector(&self) -> Result<BTreeMap<String, String>> {
        let conn = self.conn.lock().unwrap();
        let mut st = conn.prepare("SELECT origin || '/' || key, hlc FROM state")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every entry with the time this machine received it.
    pub fn state_all(&self) -> Result<Vec<(EphEntry, u64)>> {
        let conn = self.conn.lock().unwrap();
        let mut st = conn.prepare("SELECT origin, key, hlc, value, sig, received_ms FROM state")?;
        let rows = st.query_map([], |r| {
            let value: String = r.get(3)?;
            Ok((
                EphEntry {
                    origin: r.get(0)?,
                    key: r.get(1)?,
                    hlc: r.get(2)?,
                    value: RawValue::from_string(value).map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, Box::new(e))
                    })?,
                    sig: r.get(4)?,
                },
                r.get::<_, i64>(5)? as u64,
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Entries the holder of `theirs` is missing or holds an older copy of.
    pub fn state_newer_than(&self, theirs: &BTreeMap<String, String>) -> Result<Vec<EphEntry>> {
        Ok(self
            .state_all()?
            .into_iter()
            .map(|(e, _)| e)
            .filter(|e| theirs.get(&format!("{}/{}", e.origin, e.key)).map_or(true, |h| *h < e.hlc))
            .collect())
    }

    pub fn state_forget(&self, origin: &str) -> Result<()> {
        self.conn.lock().unwrap().execute("DELETE FROM state WHERE origin = ?1", [origin])?;
        Ok(())
    }

    // ---- local only ----

    pub fn meta_get(&self, k: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row("SELECT v FROM meta WHERE k = ?1", [k], |r| r.get(0)).optional()?)
    }

    pub fn meta_set(&self, k: &str, v: &str) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO meta (k, v) VALUES (?1, ?2) ON CONFLICT (k) DO UPDATE SET v = excluded.v",
            params![k, v],
        )?;
        Ok(())
    }

    /// Keep a raw sample; samples older than `keep_ms` are dropped.
    pub fn metrics_add(&self, m: &Metrics, keep_ms: u64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO metrics_raw (ts_ms, sample) VALUES (?1, ?2)",
            params![m.ts_ms as i64, serde_json::to_string(m)?],
        )?;
        conn.execute("DELETE FROM metrics_raw WHERE ts_ms < ?1", [m.ts_ms.saturating_sub(keep_ms) as i64])?;
        Ok(())
    }

    /// Average the raw samples in [from, to) into one rollup point.
    pub fn metrics_rollup(&self, from_ms: u64, to_ms: u64, keep_ms: u64) -> Result<Option<Rollup>> {
        let conn = self.conn.lock().unwrap();
        let mut st = conn.prepare("SELECT sample FROM metrics_raw WHERE ts_ms >= ?1 AND ts_ms < ?2")?;
        let (mut cpu, mut mem, mut n) = (0f64, 0f64, 0u32);
        for s in st.query_map(params![from_ms as i64, to_ms as i64], |r| r.get::<_, String>(0))? {
            let m: Metrics = serde_json::from_str(&s?)?;
            cpu += m.cpu_pct as f64;
            mem += if m.mem_total > 0 { m.mem_used as f64 * 100.0 / m.mem_total as f64 } else { 0.0 };
            n += 1;
        }
        if n == 0 {
            return Ok(None);
        }
        let r = Rollup { ts_ms: from_ms, cpu_pct: (cpu / n as f64) as f32, mem_pct: (mem / n as f64) as f32 };
        conn.execute(
            "INSERT OR REPLACE INTO metrics_rollup (ts_ms, cpu_pct, mem_pct) VALUES (?1, ?2, ?3)",
            params![r.ts_ms as i64, r.cpu_pct as f64, r.mem_pct as f64],
        )?;
        conn.execute("DELETE FROM metrics_rollup WHERE ts_ms < ?1", [to_ms.saturating_sub(keep_ms) as i64])?;
        Ok(Some(r))
    }

    pub fn metrics_rollups_since(&self, since_ms: u64) -> Result<Vec<Rollup>> {
        let conn = self.conn.lock().unwrap();
        let mut st = conn.prepare("SELECT ts_ms, cpu_pct, mem_pct FROM metrics_rollup WHERE ts_ms >= ?1 ORDER BY ts_ms")?;
        let rows = st.query_map([since_ms as i64], |r| {
            Ok(Rollup { ts_ms: r.get::<_, i64>(0)? as u64, cpu_pct: r.get::<_, f64>(1)? as f32, mem_pct: r.get::<_, f64>(2)? as f32 })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("wh-store-{}-{}-{}.db", name, std::process::id(), wh_core::now_ms()));
        let _ = std::fs::remove_file(&p);
        p
    }

    #[test]
    fn chain_append_replicate_and_reject() {
        let (pa, pb) = (tmp("a"), tmp("b"));
        let a = Store::open(&pa, None).unwrap();
        let b = Store::open(&pb, None).unwrap();
        let key = MachineKey::generate();
        let clock = Clock::new(&key.machine_id());
        let e1 = a.append(&key, &clock, Author::daemon(), "t.one", &1).unwrap();
        let e2 = a.append(&key, &clock, Author::daemon(), "t.two", &2).unwrap();
        let e3 = a.append(&key, &clock, Author::daemon(), "t.three", &3).unwrap();
        assert_eq!((e1.seq, e2.seq, e3.seq), (1, 2, 3));
        assert_eq!(e2.prev, e1.hash());

        assert_eq!(b.insert_remote(&e2).unwrap(), Insert::Gap);
        assert_eq!(b.insert_remote(&e1).unwrap(), Insert::Added);
        assert_eq!(b.insert_remote(&e1).unwrap(), Insert::Duplicate);
        assert_eq!(b.insert_remote(&e2).unwrap(), Insert::Added);
        assert_eq!(b.insert_remote(&e3).unwrap(), Insert::Added);
        assert_eq!(a.digest().unwrap(), b.digest().unwrap());
        assert_eq!(b.verify_all().unwrap(), Ok(3));

        // A second, different entry at a seq we hold is a fork and is refused.
        let fork = Event::create(&key, &clock, 2, &e1.hash(), Author::daemon(), "t.fork", &9).unwrap();
        assert!(matches!(b.insert_remote(&fork).unwrap(), Insert::Rejected(_)));
        let _ = (std::fs::remove_file(pa), std::fs::remove_file(pb));
    }

    #[test]
    fn encrypted_file_needs_its_key() {
        let p = tmp("enc");
        let k1 = "11".repeat(32);
        {
            let s = Store::open(&p, Some(&k1)).unwrap();
            s.meta_set("planted", "wheelhouse-secret-marker").unwrap();
        }
        assert!(Store::open(&p, Some(&k1)).is_ok());
        assert!(matches!(Store::open(&p, Some(&"22".repeat(32))), Err(StoreError::WrongKey)));
        assert!(matches!(Store::open(&p, None), Err(StoreError::WrongKey)));
        let bytes = std::fs::read(&p).unwrap();
        assert!(!bytes.windows(24).any(|w| w == b"wheelhouse-secret-marker"));
        assert!(!bytes.starts_with(b"SQLite format 3"));
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn state_keeps_newest() {
        let p = tmp("state");
        let s = Store::open(&p, None).unwrap();
        let key = MachineKey::generate();
        let clock = Clock::new(&key.machine_id());
        let old = EphEntry::create(&key, &clock, "hb", &1).unwrap();
        let new = EphEntry::create(&key, &clock, "hb", &2).unwrap();
        assert!(s.state_put(&new).unwrap());
        assert!(!s.state_put(&old).unwrap());
        assert_eq!(s.state_all().unwrap()[0].0.value.get(), "2");
        let _ = std::fs::remove_file(p);
    }
}
