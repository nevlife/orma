//! Pairing a message's publish with its takes and the stamp index of
//! asynchronous flows inside a node.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use orma_proto::msg::DeliveryPath;

use super::chain::Origins;
use super::stamp::AGE_MAX_NS;
use super::{NodeIx, PubKey, SubKey, TopicIx};

/// How long a publish waits for its takes; a connected subscription that has not taken it by
/// then lost it.
pub const HORIZON_NS: u64 = 5_000_000_000;
/// Stamps indexed per collector, oldest dropped first (roscope's map size).
pub const STAMP_CAP: usize = 131_072;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PairKey {
    /// `(topic, source_timestamp)`: the timestamp alone would join different topics.
    Ros(TopicIx, i64),
    /// `(SegmentId(dev, ino), ticket)`.
    Flux(u64, u64, u64),
    /// A publish call, by its number: a take pairs with it by its source timestamp's place in the
    /// call's interval (design 20.18.1).
    Call(u64),
}

/// A publish call: the `CLOCK_REALTIME` interval that holds the source timestamp the rmw gave its
/// message, and the monotonic time of the interval's end.
#[derive(Clone, Copy, Debug)]
pub struct Call {
    pub real: (i64, i64),
    pub t_end: u64,
}

impl Call {
    /// The monotonic time of `source_ts`, a time inside the call.
    pub fn mono(&self, source_ts: i64) -> u64 {
        let before_end = u64::try_from(self.real.1.saturating_sub(source_ts)).unwrap_or(0);
        self.t_end.saturating_sub(before_end)
    }
}

pub struct Sent {
    pub t: u64,
    pub publisher: PubKey,
    pub topic: TopicIx,
    /// Another publisher of the topic sent the same key: no take of it is paired.
    pub ambiguous: bool,
    /// An ambiguous take may be of this call: if no take pairs with it, it is not counted lost.
    pub contested: bool,
    pub takers: Vec<SubKey>,
    pub origins: Origins,
    /// How the publisher handed it over; a broker reader's take says broker itself.
    pub path: DeliveryPath,
    pub call: Option<Call>,
}

pub struct Pending {
    pub key: PairKey,
    pub sub: SubKey,
    pub t: u64,
    pub wake: Option<u64>,
    pub source_ts: Option<i64>,
    pub delivery: Option<u64>,
    pub take: u64,
    pub windows: u8,
    /// The path the take itself knows: a local broker take.
    pub path: Option<DeliveryPath>,
}

#[derive(Default)]
pub struct Pairing {
    pub sent: HashMap<PairKey, Sent>,
    order: VecDeque<(u64, PairKey)>,
    /// Per publisher, its subscriptions and the publish time of the first message each took.
    pub connected: HashMap<PubKey, BTreeMap<SubKey, u64>>,
    pub pending: Vec<Pending>,
    /// Per topic, the publish calls in the order of their ends: (start, end, key).
    calls: HashMap<TopicIx, VecDeque<(i64, i64, PairKey)>>,
    next_call: u64,
}

impl Pairing {
    pub fn publish(
        &mut self,
        key: PairKey,
        t: u64,
        publisher: PubKey,
        topic: TopicIx,
        origins: Origins,
        path: DeliveryPath,
    ) {
        if let Some(s) = self.sent.get_mut(&key) {
            if s.publisher != publisher {
                s.ambiguous = true;
            }
            return;
        }
        self.sent.insert(
            key,
            Sent {
                t,
                publisher,
                topic,
                ambiguous: false,
                contested: false,
                takers: Vec::new(),
                origins,
                path,
                call: None,
            },
        );
        self.order.push_back((t, key));
    }

    /// A publish call that began at `t` and ended at `call.t_end`.
    pub fn publish_call(
        &mut self,
        call: Call,
        t: u64,
        publisher: PubKey,
        topic: TopicIx,
        origins: Origins,
        path: DeliveryPath,
    ) {
        let key = PairKey::Call(self.next_call);
        self.next_call += 1;
        self.publish(key, t, publisher, topic, origins, path);
        if let Some(s) = self.sent.get_mut(&key) {
            s.call = Some(call);
        }
        let q = self.calls.entry(topic).or_default();
        // A call read in a later window can end before the last one kept.
        let at = q
            .iter()
            .rposition(|c| c.1 <= call.real.1)
            .map_or(0, |i| i + 1);
        q.insert(at, (call.real.0, call.real.1, key));
    }

    /// The publish call of `topic` whose interval holds `source_ts`; `Err` when calls of two
    /// publishers do, and those calls are contested.
    pub fn find_call(&mut self, topic: TopicIx, source_ts: i64) -> Result<Option<PairKey>, ()> {
        let Some(q) = self.calls.get(&topic) else {
            return Ok(None);
        };
        let mut holding: Vec<(PairKey, PubKey)> = Vec::new();
        for &(start, end, key) in q.iter().rev() {
            if end < source_ts {
                break;
            }
            if start <= source_ts
                && let Some(s) = self.sent.get(&key)
            {
                holding.push((key, s.publisher));
            }
        }
        let Some(&(first, publisher)) = holding.first() else {
            return Ok(None);
        };
        if holding.iter().all(|h| h.1 == publisher) {
            return Ok(Some(first));
        }
        for (key, _) in holding {
            if let Some(s) = self.sent.get_mut(&key) {
                s.contested = true;
            }
        }
        Err(())
    }

    /// Publishes older than `before`, removed.
    pub fn evict(&mut self, before: u64) -> Vec<Sent> {
        let mut out = Vec::new();
        while let Some(&(t, key)) = self.order.front() {
            if t >= before {
                break;
            }
            self.order.pop_front();
            if self.sent.get(&key).is_some_and(|s| s.t == t) {
                out.extend(self.sent.remove(&key));
            }
        }
        for s in &out {
            if let Some(q) = self.calls.get_mut(&s.topic) {
                while q.front().is_some_and(|c| !self.sent.contains_key(&c.2)) {
                    q.pop_front();
                }
                if q.is_empty() {
                    self.calls.remove(&s.topic);
                }
            }
        }
        out
    }
}

pub struct StampTake {
    /// The input topics that took this stamp in the node, each with the number of its last take;
    /// more than one is ambiguous.
    pub inputs: Vec<(TopicIx, u64)>,
    pub t: u64,
}

#[derive(Default)]
pub struct StampIndex {
    map: HashMap<(NodeIx, u64), StampTake>,
    order: VecDeque<(u64, NodeIx, u64)>,
    /// Nodes that took a message with a stamp that passed the clock check.
    pub stamped: HashSet<NodeIx>,
}

impl StampIndex {
    pub fn take(&mut self, node: NodeIx, stamp_ns: u64, topic: TopicIx, t: u64, take: u64) {
        self.stamped.insert(node);
        let e = self
            .map
            .entry((node, stamp_ns))
            .or_insert_with(|| StampTake {
                inputs: Vec::new(),
                t,
            });
        match e.inputs.iter_mut().find(|i| i.0 == topic) {
            Some(i) => i.1 = take,
            None => e.inputs.push((topic, take)),
        }
        e.t = t;
        self.order.push_back((t, node, stamp_ns));
        while self.order.len() > STAMP_CAP {
            self.drop_front();
        }
    }

    pub fn find(&self, node: NodeIx, stamp_ns: u64) -> Option<&StampTake> {
        self.map.get(&(node, stamp_ns))
    }

    fn drop_front(&mut self) {
        if let Some((t, node, stamp)) = self.order.pop_front()
            && self.map.get(&(node, stamp)).is_some_and(|e| e.t == t)
        {
            self.map.remove(&(node, stamp));
        }
    }

    pub fn evict(&mut self, now: u64) {
        let before = now.saturating_sub(AGE_MAX_NS);
        while self.order.front().is_some_and(|&(t, _, _)| t < before) {
            self.drop_front();
        }
    }
}
