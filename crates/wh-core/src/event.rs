use crate::{clock, keys, Clock, CoreError, MachineId, MachineKey};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

pub const GENESIS_PREV: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// Who caused an event: the human, an agent session, or the daemon itself.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Author {
    pub kind: String,
    pub id: String,
}

impl Author {
    pub fn daemon() -> Self {
        Self { kind: "daemon".into(), id: String::new() }
    }
    pub fn human() -> Self {
        Self { kind: "human".into(), id: String::new() }
    }
    pub fn session(id: &str) -> Self {
        Self { kind: "session".into(), id: id.into() }
    }
}

/// One entry in a machine's append-only log. `seq` counts from 1 with no gaps
/// and `prev` is the hash of the entry before it, so a log cannot be edited or
/// reordered without breaking every later entry.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Event {
    pub id: String,
    pub origin: MachineId,
    pub seq: u64,
    pub prev: String,
    pub author: Author,
    pub kind: String,
    pub payload: Box<RawValue>,
    pub sig: String,
}

fn put(buf: &mut Vec<u8>, field: &[u8]) {
    buf.extend_from_slice(&(field.len() as u32).to_be_bytes());
    buf.extend_from_slice(field);
}

impl Event {
    pub fn create<P: Serialize>(
        key: &MachineKey,
        clock: &Clock,
        seq: u64,
        prev: &str,
        author: Author,
        kind: &str,
        payload: &P,
    ) -> Result<Self, CoreError> {
        let mut ev = Event {
            id: clock.next_id(),
            origin: key.machine_id(),
            seq,
            prev: prev.to_string(),
            author,
            kind: kind.to_string(),
            payload: RawValue::from_string(serde_json::to_string(payload)?)?,
            sig: String::new(),
        };
        ev.sig = key.sign(&ev.signing_bytes());
        Ok(ev)
    }

    pub fn signing_bytes(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(256 + self.payload.get().len());
        b.extend_from_slice(b"WH-EVENT-1");
        put(&mut b, self.id.as_bytes());
        put(&mut b, self.origin.as_bytes());
        put(&mut b, &self.seq.to_be_bytes());
        put(&mut b, self.prev.as_bytes());
        put(&mut b, self.author.kind.as_bytes());
        put(&mut b, self.author.id.as_bytes());
        put(&mut b, self.kind.as_bytes());
        put(&mut b, self.payload.get().as_bytes());
        b
    }

    pub fn hash(&self) -> String {
        let mut b = self.signing_bytes();
        put(&mut b, self.sig.as_bytes());
        crate::sha256_hex(&b)
    }

    /// Checks that stand on the event alone: the id belongs to the origin and
    /// the origin signed it. Chain position is checked by the store.
    pub fn verify(&self) -> Result<(), CoreError> {
        if self.origin.len() != 64 {
            return Err(CoreError::Invalid("origin is not a machine id".into()));
        }
        if clock::id_node(&self.id) != Some(&self.origin[..16]) {
            return Err(CoreError::Invalid("id does not belong to origin".into()));
        }
        if self.seq == 0 {
            return Err(CoreError::Invalid("seq starts at 1".into()));
        }
        if !keys::verify(&self.origin, &self.signing_bytes(), &self.sig) {
            return Err(CoreError::Invalid("bad signature".into()));
        }
        Ok(())
    }

    pub fn payload_as<T: for<'de> Deserialize<'de>>(&self) -> Result<T, CoreError> {
        Ok(serde_json::from_str(self.payload.get())?)
    }
}

/// Latest-value state that a machine publishes about itself (heartbeat,
/// metrics, live session list). Signed, replicated, newest wins, and kept
/// outside the hash chain so it can be overwritten without growing the log.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EphEntry {
    pub origin: MachineId,
    pub key: String,
    pub hlc: String,
    pub value: Box<RawValue>,
    pub sig: String,
}

impl EphEntry {
    pub fn create<P: Serialize>(
        key: &MachineKey,
        clock: &Clock,
        name: &str,
        value: &P,
    ) -> Result<Self, CoreError> {
        let mut e = EphEntry {
            origin: key.machine_id(),
            key: name.to_string(),
            hlc: clock.next_id(),
            value: RawValue::from_string(serde_json::to_string(value)?)?,
            sig: String::new(),
        };
        e.sig = key.sign(&e.signing_bytes());
        Ok(e)
    }

    fn signing_bytes(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(128 + self.value.get().len());
        b.extend_from_slice(b"WH-STATE-1");
        put(&mut b, self.origin.as_bytes());
        put(&mut b, self.key.as_bytes());
        put(&mut b, self.hlc.as_bytes());
        put(&mut b, self.value.get().as_bytes());
        b
    }

    pub fn verify(&self) -> bool {
        self.origin.len() == 64
            && clock::id_node(&self.hlc) == Some(&self.origin[..16])
            && keys::verify(&self.origin, &self.signing_bytes(), &self.sig)
    }

    pub fn value_as<T: for<'de> Deserialize<'de>>(&self) -> Result<T, CoreError> {
        Ok(serde_json::from_str(self.value.get())?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_verify_and_tamper() {
        let key = MachineKey::generate();
        let clock = Clock::new(&key.machine_id());
        let ev = Event::create(&key, &clock, 1, GENESIS_PREV, Author::daemon(), "t.x", &serde_json::json!({"a":1})).unwrap();
        ev.verify().unwrap();
        let wire = serde_json::to_string(&ev).unwrap();
        let back: Event = serde_json::from_str(&wire).unwrap();
        back.verify().unwrap();
        assert_eq!(back.hash(), ev.hash());
        let mut bad = back.clone();
        bad.payload = RawValue::from_string("{\"a\":2}".into()).unwrap();
        assert!(bad.verify().is_err());
        let other = MachineKey::generate();
        let mut forged = ev.clone();
        forged.origin = other.machine_id();
        assert!(forged.verify().is_err());
    }
}
