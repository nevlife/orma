//! The links `armo_cause` declares (design 21): the take each message address, or Python key,
//! was last bound to, and the inputs named for each output not yet published.

use std::collections::{HashMap, VecDeque};

use super::TopicIx;
use super::pair::STAMP_CAP;
use super::stamp::AGE_MAX_NS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Taken {
    pub topic: TopicIx,
    pub t: u64,
    pub take: u64,
}

/// The inputs named for one output, in call order; `None` for a message armo did not see taken.
pub type Named = Vec<Option<Taken>>;

#[derive(Default)]
pub struct Causes {
    taken: HashMap<(u32, u64), Taken>,
    order: VecDeque<(u64, u32, u64)>,
    named: HashMap<(u32, u64), (u64, Named)>,
}

impl Causes {
    pub fn bind(&mut self, pid: u32, key: u64, taken: Taken) {
        self.taken.insert((pid, key), taken);
        self.order.push_back((taken.t, pid, key));
        while self.order.len() > STAMP_CAP {
            self.drop_front();
        }
    }

    pub fn name(&mut self, pid: u32, out: u64, input: u64, t: u64) {
        let found = self.taken.get(&(pid, input)).copied();
        let e = self
            .named
            .entry((pid, out))
            .or_insert_with(|| (t, Vec::new()));
        e.0 = t;
        e.1.push(found);
    }

    pub fn publish(&mut self, pid: u32, out: u64) -> Option<Named> {
        self.named.remove(&(pid, out)).map(|(_, n)| n)
    }

    fn drop_front(&mut self) {
        if let Some((t, pid, key)) = self.order.pop_front()
            && self.taken.get(&(pid, key)).is_some_and(|e| e.t == t)
        {
            self.taken.remove(&(pid, key));
        }
    }

    pub fn evict(&mut self, now: u64) {
        let before = now.saturating_sub(AGE_MAX_NS);
        while self.order.front().is_some_and(|&(t, _, _)| t < before) {
            self.drop_front();
        }
        self.named.retain(|_, (t, _)| *t >= before);
    }
}
