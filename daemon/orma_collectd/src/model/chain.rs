//! Chains measured end to end over the topics the user names (design 20.6), their early
//! deadline miss checks (20.14) and overdue checks (20.22), and the checks of the chain and
//! latest-node settings that the server and `orma analyze` share.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, VecDeque};

use orma_proto::msg::{Chain, ChainAlarm, ChainEarly, ChainMode, ChainSpec, EarlyStage};
use regex::Regex;

use super::lat::LatAcc;
use super::pair::STAMP_CAP;
use super::stamp::AGE_MAX_NS;

/// `(chain, time of the source's publish)` for each lineage chain a message carries.
pub type Origins = Vec<(usize, u64)>;

/// An overdue chain keeps its instance's stages in a `u64` each.
const OVERDUE_TOPICS: usize = 64;

pub fn check(chains: &[ChainSpec]) -> Result<(), String> {
    for c in chains {
        if c.topics.len() < 2 {
            return Err(format!("chain {:?} needs at least two topics", c.name));
        }
        if let Some(t) = c.topics.iter().find(|t| t.ends_with(":first")) {
            return Err(format!(
                "chain {:?}: {t:?} is not a topic: :first is of the whole chain and goes after \
                 the last topic",
                c.name
            ));
        }
        if c.deadline.as_ref().is_some_and(|d| d.overdue) && c.topics.len() > OVERDUE_TOPICS {
            return Err(format!(
                "chain {:?} with overdue has more than {OVERDUE_TOPICS} topics",
                c.name
            ));
        }
        if let Some(d) = &c.deadline
            && d.constraints_ns.len() != c.topics.len() - 1
        {
            return Err(format!(
                "chain {:?} has {} stages but {} constraints",
                c.name,
                c.topics.len() - 1,
                d.constraints_ns.len()
            ));
        }
    }
    Ok(())
}

/// `latest_nodes` as regular expressions over whole node names.
pub fn latest_nodes(res: &[String]) -> Result<Vec<Regex>, String> {
    res.iter()
        .map(|r| Regex::new(&format!("^(?:{r})$")).map_err(|e| format!("latest_nodes {r:?}: {e}")))
        .collect()
}

/// A `first` chain's source publish whose steps are still being found.
struct Run {
    t0: u64,
    next: usize,
    last: u64,
}

/// A source publish of an overdue chain. Bit `k` is the publish on `topics[k]`: `started` when
/// one was handled, `fired` when its check alarmed (or, on the last topic, counted a miss).
#[derive(Default)]
struct Instance {
    started: u64,
    fired: u64,
}

#[derive(Default)]
struct ChainWin {
    e2e: LatAcc,
    steps: Vec<LatAcc>,
    broken: u64,
    /// One per stage when the chain has a deadline.
    early: Vec<EarlyStage>,
    misses: u64,
    unfinished: u64,
    unfinished_on_time: u64,
}

#[derive(Default)]
pub struct Chains {
    pub specs: Vec<ChainSpec>,
    /// Per topic, the chains and positions it is at, once looked up.
    at: HashMap<usize, Vec<(usize, usize)>>,
    runs: Vec<Option<Run>>,
    win: Vec<ChainWin>,
    pub alarms: Vec<ChainAlarm>,
    /// The origins of each take, by take number, oldest dropped first.
    taken: HashMap<u64, Origins>,
    order: VecDeque<(u64, u64)>,
    /// The origins of the last intra-process publish per topic, which the callback it starts
    /// takes.
    pub intra: HashMap<usize, Origins>,
    /// Per overdue chain and `topics[k]`, when after the source its check is due: the stage's
    /// constraint (0 below 0), on the last topic the deadline. Empty for other chains.
    due_after: Vec<Vec<u64>>,
    /// By `(chain, source time)`, kept until evicted so a late publish finds its alarm.
    open: HashMap<(usize, u64), Instance>,
    opened: VecDeque<(u64, usize)>,
    /// Each open instance's next check, `(time, chain, source time)`; one per instance at most,
    /// some stale (the stage started, the instance evicted), which `fire` skips.
    checks: BinaryHeap<Reverse<(u64, usize, u64)>>,
}

impl Chains {
    pub fn new(specs: Vec<ChainSpec>) -> Chains {
        let due_after = specs
            .iter()
            .map(|s| match &s.deadline {
                Some(d) if d.overdue => std::iter::once(0)
                    .chain(
                        d.constraints_ns[1..]
                            .iter()
                            .map(|&c| c.max(0).cast_unsigned()),
                    )
                    .chain([d.deadline_ns])
                    .collect(),
                _ => Vec::new(),
            })
            .collect();
        let mut c = Chains {
            runs: specs.iter().map(|_| None).collect(),
            specs,
            due_after,
            ..Chains::default()
        };
        c.end_window();
        c
    }

    pub fn is_empty(&self) -> bool {
        self.specs.is_empty()
    }

    /// A topic is named by its name or its entity id.
    pub fn positions(
        &mut self,
        topic: usize,
        name: &str,
        id: impl FnOnce() -> String,
    ) -> Vec<(usize, usize)> {
        let specs = &self.specs;
        self.at
            .entry(topic)
            .or_insert_with(|| {
                let id = id();
                let mut at = Vec::new();
                for (c, spec) in specs.iter().enumerate() {
                    for (k, t) in spec.topics.iter().enumerate() {
                        if t == name || *t == id {
                            at.push((c, k));
                        }
                    }
                }
                at
            })
            .clone()
    }

    pub fn lineage(&self, chain: usize) -> bool {
        self.specs[chain].mode == ChainMode::Lineage
    }

    pub fn took(&mut self, take: u64, t: u64, origins: Origins) {
        self.taken.insert(take, origins);
        self.order.push_back((t, take));
        while self.order.len() > STAMP_CAP {
            self.drop_front();
        }
    }

    pub fn origin(&self, take: u64, chain: usize) -> Option<u64> {
        self.taken
            .get(&take)?
            .iter()
            .find(|(c, _)| *c == chain)
            .map(|(_, t)| *t)
    }

    fn drop_front(&mut self) {
        if let Some((_, take)) = self.order.pop_front() {
            self.taken.remove(&take);
        }
    }

    pub fn evict(&mut self, now: u64) {
        let before = now.saturating_sub(AGE_MAX_NS);
        while self.order.front().is_some_and(|&(t, _)| t < before) {
            self.drop_front();
        }
        while self.opened.front().is_some_and(|&(t0, _)| t0 < before) {
            self.close_front();
        }
    }

    fn close_front(&mut self) {
        if let Some((t0, chain)) = self.opened.pop_front() {
            self.open.remove(&(chain, t0));
        }
    }

    /// Fires the checks due before `t`: handling records in time order with this before each
    /// one, an instance is overdue exactly when no publish came by its check's time.
    pub fn due(&mut self, t: u64) {
        while let Some(&Reverse((at, chain, t0))) = self.checks.peek()
            && at < t
        {
            self.checks.pop();
            self.fire(chain, t0, at);
        }
    }

    /// The checks of one instance due at `at`, then its next check.
    fn fire(&mut self, chain: usize, t0: u64, at: u64) {
        let Some(inst) = self.open.get_mut(&(chain, t0)) else {
            return;
        };
        let after = &self.due_after[chain];
        let spec = &self.specs[chain];
        let deadline_ns = spec.deadline.as_ref().map_or(0, |d| d.deadline_ns);
        let w = &mut self.win[chain];
        let last = after.len() - 1;
        let mut next: Option<u64> = None;
        for (k, &a) in after.iter().enumerate().skip(1) {
            if (inst.started | inst.fired) & (1 << k) != 0 {
                continue;
            }
            let due = t0.saturating_add(a);
            if due > at {
                next = Some(next.map_or(due, |n| n.min(due)));
                continue;
            }
            inst.fired |= 1 << k;
            if k == last {
                w.misses += 1;
                w.unfinished += 1;
                continue;
            }
            let s = &mut w.early[k];
            s.alarms += 1;
            s.overdue += 1;
            self.alarms.push(ChainAlarm {
                chain: spec.name.clone(),
                stage: k as u32,
                topic: spec.topics[k].clone(),
                next_topic: spec.topics[k + 1].clone(),
                t_source_ns: t0,
                elapsed_ns: a.saturating_add(1),
                constraint_ns: s.constraint_ns,
                deadline_ns,
                overdue: true,
            });
        }
        if let Some(n) = next {
            self.checks.push(Reverse((n, chain, t0)));
        }
    }

    /// A source publish of an overdue chain: its instance and first check.
    fn open(&mut self, chain: usize, t0: u64) {
        if self.open.contains_key(&(chain, t0)) {
            return;
        }
        self.open.insert((chain, t0), Instance::default());
        self.opened.push_back((t0, chain));
        while self.opened.len() > STAMP_CAP {
            self.close_front();
        }
        // Each open instance has one check at most; the rest are of evicted ones.
        if self.checks.len() > 2 * STAMP_CAP {
            let open = &self.open;
            self.checks
                .retain(|Reverse((_, c, t))| open.contains_key(&(*c, *t)));
        }
        let first = self.due_after[chain][1..]
            .iter()
            .min()
            .map_or(0, |&a| t0.saturating_add(a));
        self.checks.push(Reverse((first, chain, t0)));
    }

    /// A lineage publish on `topics[k]` with the origin it reached or none.
    pub fn step(&mut self, chain: usize, k: usize, t: u64, origin: Option<u64>) {
        let last = self.specs[chain].topics.len() - 1;
        let Some(o) = origin else {
            self.win[chain].broken += 1;
            return;
        };
        let elapsed = t.saturating_sub(o);
        self.reached(chain, k, o, elapsed);
        if k > 0 {
            let w = &mut self.win[chain];
            w.steps[k - 1].add(elapsed);
            if k == last {
                w.e2e.add(elapsed);
            }
        }
    }

    /// One instance's publish on `topics[k]`, `elapsed` after its source's at `t0`: the start of
    /// stage `k`, checked against its constraint, or on the last topic the end, against the deadline.
    /// One comparison: the constraints were computed offline. In an overdue chain only the first
    /// publish per instance and topic counts, and none after its check fired.
    fn reached(&mut self, chain: usize, k: usize, t0: u64, elapsed: u64) {
        let Some((deadline_ns, overdue)) =
            (self.specs[chain].deadline.as_ref()).map(|d| (d.deadline_ns, d.overdue))
        else {
            return;
        };
        if overdue && k == 0 {
            self.open(chain, t0);
        }
        let spec = &self.specs[chain];
        let w = &mut self.win[chain];
        let late = match w.early.get(k) {
            Some(s) => i64::try_from(elapsed).unwrap_or(i64::MAX) > s.constraint_ns,
            None => elapsed > deadline_ns,
        };
        if overdue
            && k > 0
            && let Some(inst) = self.open.get_mut(&(chain, t0))
        {
            let bit = 1 << k;
            let first = inst.started & bit == 0;
            inst.started |= bit;
            if !first {
                return;
            }
            if inst.fired & bit != 0 {
                match w.early.get_mut(k) {
                    Some(s) if late => s.worst_ns = s.worst_ns.max(Some(elapsed)),
                    Some(s) => s.overdue_on_time += 1,
                    None if late => {}
                    None => w.unfinished_on_time += 1,
                }
                return;
            }
        }
        if !late {
            return;
        }
        match w.early.get_mut(k) {
            Some(s) => {
                s.alarms += 1;
                s.worst_ns = s.worst_ns.max(Some(elapsed));
                self.alarms.push(ChainAlarm {
                    chain: spec.name.clone(),
                    stage: k as u32,
                    topic: spec.topics[k].clone(),
                    next_topic: spec.topics[k + 1].clone(),
                    t_source_ns: t0,
                    elapsed_ns: elapsed,
                    constraint_ns: s.constraint_ns,
                    deadline_ns,
                    overdue: false,
                });
            }
            None => w.misses += 1,
        }
    }

    /// A publish on `topics[k]` of a `first` chain; the source's time when it is a step or the
    /// source.
    pub fn first(&mut self, chain: usize, k: usize, t: u64) -> Option<u64> {
        let last = self.specs[chain].topics.len() - 1;
        if k == 0 {
            if self.runs[chain].is_some() {
                self.win[chain].broken += 1;
            }
            self.runs[chain] = Some(Run {
                t0: t,
                next: 1,
                last: t,
            });
            self.reached(chain, 0, t, 0);
            return Some(t);
        }
        let r = self.runs[chain]
            .as_mut()
            .filter(|r| r.next == k && t > r.last)?;
        let t0 = r.t0;
        r.next += 1;
        r.last = t;
        let w = &mut self.win[chain];
        w.steps[k - 1].add(t - t0);
        if k == last {
            w.e2e.add(t - t0);
            self.runs[chain] = None;
        }
        self.reached(chain, k, t0, t - t0);
        Some(t0)
    }

    pub fn rows(&self) -> Vec<Chain> {
        self.specs
            .iter()
            .zip(&self.win)
            .map(|(s, w)| Chain {
                name: s.name.clone(),
                mode: s.mode,
                topics: s.topics.clone(),
                count: w.e2e.n,
                e2e: w.e2e.lat(),
                steps: w.steps.iter().map(LatAcc::lat).collect(),
                broken: w.broken,
                early: s.deadline.as_ref().map(|d| ChainEarly {
                    deadline_ns: d.deadline_ns,
                    misses: w.misses,
                    stages: w.early.clone(),
                    unfinished: w.unfinished,
                    unfinished_on_time: w.unfinished_on_time,
                }),
            })
            .collect()
    }

    pub fn end_window(&mut self) {
        self.win = self
            .specs
            .iter()
            .map(|s| ChainWin {
                steps: vec![LatAcc::default(); s.topics.len() - 1],
                early: s
                    .deadline
                    .iter()
                    .flat_map(|d| &d.constraints_ns)
                    .map(|&c| EarlyStage {
                        constraint_ns: c,
                        alarms: 0,
                        worst_ns: None,
                        overdue: 0,
                        overdue_on_time: 0,
                    })
                    .collect(),
                ..ChainWin::default()
            })
            .collect();
    }
}
