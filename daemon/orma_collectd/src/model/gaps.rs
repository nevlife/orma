//! Sequence numbers one writer skipped (design 20.15.4, 20.16.4).

use std::collections::BTreeMap;

/// The most skipped numbers that wait; older ones count at once.
const MISSING_MAX: u64 = 1 << 16;

#[derive(Default)]
pub struct Gaps {
    last: Option<u64>,
    /// Skipped numbers that may still come, with when they were skipped.
    missing: BTreeMap<u64, u64>,
}

impl Gaps {
    /// `seq` came at `t`: the numbers now lost. A skipped number is, once it has not come for
    /// `wait_ns`. The first number has no gap before it, and one not above the last is late or a
    /// duplicate.
    pub fn next(&mut self, t: u64, seq: u64, wait_ns: u64) -> u64 {
        let mut lost = 0;
        match self.last {
            Some(last) if seq > last + 1 && wait_ns == 0 => lost = seq - last - 1,
            Some(last) if seq > last + 1 => {
                let from = (last + 1).max(seq.saturating_sub(MISSING_MAX));
                lost = from - last - 1;
                for s in from..seq {
                    self.missing.insert(s, t);
                }
            }
            _ => {
                self.missing.remove(&seq);
            }
        }
        self.last = self.last.max(Some(seq));
        lost + self.expire(t, wait_ns)
    }

    /// The skipped numbers whose wait is over at `t`.
    pub fn expire(&mut self, t: u64, wait_ns: u64) -> u64 {
        let mut lost = 0;
        while let Some((&s, &skipped)) = self.missing.first_key_value() {
            if t.saturating_sub(skipped) < wait_ns && self.missing.len() as u64 <= MISSING_MAX {
                break;
            }
            self.missing.remove(&s);
            lost += 1;
        }
        lost
    }

    /// Goes on from `seq` without counting: what came before it was not all seen.
    pub fn restart(&mut self, seq: u64) {
        *self = Gaps {
            last: Some(seq),
            missing: BTreeMap::new(),
        };
    }
}
