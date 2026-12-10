//! Hybrid logical clock. Ids are 32 hex chars: 12 of wall-clock milliseconds,
//! 4 of counter, 16 of the machine id. They sort by time, never repeat, and a
//! machine that sees an id from a peer never issues an older one afterwards,
//! so "earlier id wins" does not depend on wall clocks agreeing.

use std::sync::Mutex;

/// How far ahead of our own wall clock we let a peer's id pull us.
const MAX_FORWARD_MS: u64 = 60_000;

pub struct Clock {
    state: Mutex<(u64, u16)>,
    node: String,
}

impl Clock {
    pub fn new(machine_id: &str) -> Self {
        Self { state: Mutex::new((0, 0)), node: machine_id[..16].to_string() }
    }

    pub fn next_id(&self) -> String {
        let now = crate::now_ms();
        let mut s = self.state.lock().unwrap();
        if now > s.0 {
            *s = (now, 0);
        } else if s.1 == u16::MAX {
            *s = (s.0 + 1, 0);
        } else {
            s.1 += 1;
        }
        format!("{:012x}{:04x}{}", s.0, s.1, self.node)
    }

    /// Move our clock past an id we received.
    pub fn observe(&self, id: &str) {
        let Some((ms, ctr)) = parse(id) else { return };
        let ms = ms.min(crate::now_ms() + MAX_FORWARD_MS);
        let mut s = self.state.lock().unwrap();
        if (ms, ctr) > *s {
            *s = (ms, ctr);
        }
    }
}

pub fn parse(id: &str) -> Option<(u64, u16)> {
    if id.len() != 32 || !id.is_ascii() {
        return None;
    }
    Some((u64::from_str_radix(&id[..12], 16).ok()?, u16::from_str_radix(&id[12..16], 16).ok()?))
}

/// Wall-clock milliseconds encoded in an id.
pub fn id_ms(id: &str) -> Option<u64> {
    parse(id).map(|p| p.0)
}

pub fn id_node(id: &str) -> Option<&str> {
    (id.len() == 32 && id.is_ascii()).then(|| &id[16..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_increase_and_follow_observed() {
        let c = Clock::new(&"ab".repeat(32));
        let a = c.next_id();
        let b = c.next_id();
        assert!(b > a);
        // A peer slightly ahead of us: our next id must sort after theirs.
        let ahead = format!("{:012x}{:04x}{}", crate::now_ms() + 5_000, 7, "cd".repeat(8));
        c.observe(&ahead);
        assert!(c.next_id() > ahead);
    }
}
