//! Seeded random pipelines against the lineage chains (design 20.6, 20.21). The generator knows
//! the source publish each output descends from in every chain; the model must name that one, or
//! none where the design says it cannot know, however the records reach it.
//!
//! `ORMA_CHAIN_SEED=<n>` alone runs that seed, `ORMA_CHAIN_RUNS=<n>` the seeds from it (or 0).
//!
//! The oracle takes these from the design, not from the code:
//! - Each `settle` or `window` handles the records it has up to its time, in time order; a record
//!   fed after the call that covered its time goes to the next call (6.9, 20.20).
//! - A take pairs once both it and its publish are handled, in either order (20.21, a commit traced
//!   after its take). A publish of the taking node handled before that carries no origin and is
//!   broken (20.6 limit; 20.20 on records that come late).
//! - A take waits for its publish until the end of the window after its own, then is dropped (6.9).
//! - A take whose record was lost gives no origin: the chain breaks instead of going on from another
//!   frame (20.21).
//! - Not generated, as the design leaves them to a guess: a lost take on the input a `latest` link
//!   reads (20.7), and a publish inside the callback of one message with the stamp of another.
//! - A chain with a deadline alarms on each publish its origin reaches past the constraint; with
//!   `overdue`, a stage's check fires before the first record after its time, or at the end of
//!   the first call past it, unless a publish of the instance on its topic was handled before.
//!   Only that first publish counts (20.22).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;

use orma_collectd::model::{Model, Sample};
use orma_common::Plain;
use orma_common::events::*;
use orma_proto::Ingest;
use orma_proto::msg::{
    ChainAlarm, ChainDeadline, ChainEarly, ChainMode, ChainSpec, EarlyStage, Method, Window,
};
use orma_proto::records;

const W: u64 = 1_000_000_000;
const MS: u64 = 1_000_000;
const US: u64 = 1_000;
const T0: u64 = 100 * W;
const REAL: u64 = 1_790_000_000 * W;
const FP: u64 = 0x0123_4567_89ab_cdef;
const RUNS: u64 = 3000;

fn wall(t: u64) -> u64 {
    let real = t + REAL;
    (real / W) | ((real % W) << 32)
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// In `lo..=hi`.
    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.next() % (hi - lo + 1)
    }

    fn chance(&mut self, per_mille: u64) -> bool {
        self.next() % 1000 < per_mille
    }

    fn shuffle<T>(&mut self, xs: &mut [T]) {
        for i in (1..xs.len()).rev() {
            xs.swap(i, self.range(0, i as u64) as usize);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tr {
    Ros,
    Flux,
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Source,
    /// Publishes in the callback of its input, with the input's stamp or a new one.
    Sync {
        keep: bool,
    },
    /// Publishes from another thread after the callback, with the stamp of this input or, with
    /// `lag`, of the one before.
    Stamp {
        lag: bool,
    },
    /// ROS, both inputs of one stamp (`message_filters` `ExactTime`).
    TimeSync,
    /// ROS, publishes in the callback of input `trigger`; the other is a `latest` link.
    Latest {
        trigger: usize,
    },
    /// flux `Join`; the output has the stamp of input 0, of input 1, or (2) a new one.
    Join {
        stamp: usize,
    },
}

#[derive(Debug)]
struct Node {
    kind: Kind,
    proc: u32,
    inputs: Vec<usize>,
    output: usize,
    /// Per mille of the inputs it publishes nothing for.
    drop: u64,
}

#[derive(Debug, Default)]
struct Pipeline {
    procs: u32,
    topics: Vec<Tr>,
    nodes: Vec<Node>,
    /// Two sources stamp a frame alike.
    shared: bool,
    chains: Vec<Vec<usize>>,
}

impl Pipeline {
    fn name(&self, topic: usize) -> String {
        let t = if self.topics[topic] == Tr::Ros {
            'r'
        } else {
            'f'
        };
        format!("/{t}{topic}")
    }

    fn add(&mut self, rng: &mut Rng, kind: Kind, inputs: Vec<usize>, out: Tr) -> usize {
        let output = self.topics.len();
        self.topics.push(out);
        let drop = if !matches!(kind, Kind::Source) && rng.chance(300) {
            rng.range(50, 300)
        } else {
            0
        };
        let proc = rng.range(0, u64::from(self.procs) - 1) as u32;
        self.nodes.push(Node {
            kind,
            proc,
            inputs,
            output,
            drop,
        });
        output
    }

    fn new(rng: &mut Rng) -> Pipeline {
        let mut p = Pipeline {
            procs: rng.range(2, 4) as u32,
            ..Pipeline::default()
        };
        let tr = |rng: &mut Rng| if rng.chance(500) { Tr::Ros } else { Tr::Flux };
        let merge = rng.chance(600).then(|| match rng.range(0, 2) {
            0 => Kind::TimeSync,
            1 => Kind::Latest {
                trigger: rng.range(0, 1) as usize,
            },
            _ => Kind::Join {
                stamp: rng.range(0, 2) as usize,
            },
        });
        let need = match merge {
            Some(Kind::Join { .. }) => Some(Tr::Flux),
            Some(_) => Some(Tr::Ros),
            None => None,
        };
        // The inputs of an exact merge meet only if every node before it keeps the stamp.
        let exact = matches!(merge, Some(Kind::TimeSync));
        let line = |rng: &mut Rng| {
            if rng.chance(500) {
                Kind::Sync {
                    keep: exact || rng.chance(500),
                }
            } else {
                Kind::Stamp {
                    lag: !exact && rng.chance(400),
                }
            }
        };
        let source = tr(rng);
        let mut a = p.add(rng, Kind::Source, Vec::new(), source);
        let mut branch = vec![a];
        let n = rng.range(1, 3);
        for i in 0..n {
            let out = match need {
                Some(t) if i == n - 1 => t,
                _ => tr(rng),
            };
            let kind = line(rng);
            a = p.add(rng, kind, vec![a], out);
            branch.push(a);
        }
        if let (Some(kind), Some(need)) = (merge, need) {
            let mut b = if rng.chance(500) {
                p.shared = exact || rng.chance(500);
                let t = tr(rng);
                p.add(rng, Kind::Source, Vec::new(), t)
            } else {
                branch[rng.range(0, branch.len() as u64 - 2) as usize]
            };
            if p.topics[b] != need || rng.chance(400) {
                let kind = line(rng);
                b = p.add(rng, kind, vec![b], need);
            }
            let inputs = if rng.chance(500) {
                vec![a, b]
            } else {
                vec![b, a]
            };
            let t = tr(rng);
            let out = p.add(rng, kind, inputs, t);
            if rng.chance(400) {
                let (kind, t) = (line(rng), tr(rng));
                p.add(rng, kind, vec![out], t);
            }
        }
        if p.nodes.iter().all(|n| n.proc == p.nodes[0].proc) {
            p.nodes[0].proc = (p.nodes[0].proc + 1) % p.procs;
        }
        p.chains = p.paths(rng);
        p
    }

    /// Every path from a source to a topic nobody takes (D32), and some parts of them.
    fn paths(&self, rng: &mut Rng) -> Vec<Vec<usize>> {
        let mut stack: Vec<Vec<usize>> = self
            .nodes
            .iter()
            .filter(|n| matches!(n.kind, Kind::Source))
            .map(|n| vec![n.output])
            .collect();
        let mut out: Vec<Vec<usize>> = Vec::new();
        while let Some(path) = stack.pop() {
            let last = path[path.len() - 1];
            let next: Vec<usize> = self
                .nodes
                .iter()
                .filter(|n| n.inputs.contains(&last))
                .map(|n| n.output)
                .collect();
            if next.is_empty() {
                out.push(path);
                continue;
            }
            for o in next {
                let mut q = path.clone();
                q.push(o);
                stack.push(q);
            }
        }
        for i in 0..out.len() {
            let len = out[i].len() as u64;
            if len >= 3 && rng.chance(500) {
                let from = rng.range(0, len - 2) as usize;
                let to = rng.range(from as u64 + 2, len) as usize;
                let part = out[i][from..to].to_vec();
                if !out.contains(&part) {
                    out.push(part);
                }
            }
        }
        out
    }
}

struct Rec {
    t: u64,
    pid: u32,
    bytes: Vec<u8>,
    lost: bool,
}

/// `(input topic, take)` per input a message was made from.
type Parents = Vec<(usize, usize)>;

struct Msg {
    topic: usize,
    /// The record whose time the model takes as the publish.
    rec: usize,
    stamp: u64,
    wake: u64,
    /// The source timestamp or the ticket.
    key: u64,
    parents: Parents,
}

struct Take {
    rec: usize,
    msg: usize,
    node: usize,
    input: usize,
}

fn pid(node: &Node) -> u32 {
    1000 * (node.proc + 1)
}

fn tid(n: usize, node: &Node, thread: u32) -> u32 {
    pid(node) + 1 + 2 * n as u32 + thread
}

/// ROS subscription: rcl handle, rmw `+ 1`, rclcpp `+ 2`, callback `+ 3`.
fn ros_sub(n: usize, j: usize) -> u64 {
    0x1000 + n as u64 * 0x100 + j as u64 * 0x10
}

/// ROS publisher: rcl handle, rmw `+ 1`.
fn ros_pub(n: usize) -> u64 {
    0x2000 + n as u64 * 0x100
}

/// flux channels; the endpoint of each is `+ 1`.
fn flux_sub(n: usize, j: usize) -> u64 {
    0x3000 + n as u64 * 0x100 + j as u64 * 0x10
}

fn flux_pub(n: usize) -> u64 {
    0x4000 + n as u64 * 0x100
}

struct Gen<'a> {
    rng: &'a mut Rng,
    p: &'a Pipeline,
    recs: Vec<Rec>,
    /// Microseconds that hold a record or a source's capture, so no two records share a time and
    /// a new stamp never equals another.
    used: BTreeSet<u64>,
    init: u64,
    msgs: Vec<Msg>,
    takes: Vec<Take>,
    tickets: Vec<u64>,
    next_ts: u64,
    /// Per mille of commits traced after the subscriber woke.
    late_commit: u64,
}

impl Gen<'_> {
    fn slot(&mut self, want: u64) -> u64 {
        let mut us = want.div_ceil(US);
        while !self.used.insert(us) {
            us += 1;
        }
        us * US
    }

    fn ev<T: Plain>(&mut self, pid: u32, tid: u32, t: u64, event: u16, p: T, s: &[&[u8]]) -> usize {
        let mut bytes = Vec::new();
        records::encode_positioned(&mut bytes, pid, tid, event, t, &p, s);
        self.recs.push(Rec {
            t,
            pid,
            bytes,
            lost: false,
        });
        self.recs.len() - 1
    }

    fn init_ev<T: Plain>(&mut self, pid: u32, event: u16, p: T, s: &[&[u8]]) {
        self.init += US;
        self.ev(pid, pid, self.init, event, p, s);
    }

    fn channel(&mut self, n: usize, ch: u64, topic: usize, publisher: bool) {
        let p = self.p;
        let pid = pid(&p.nodes[n]);
        let name = p.name(topic);
        let signpost = format!("/flux.v6..{}.{FP:016x}", &name[1..]);
        let init = orma_ev_flux_channel_init {
            channel: ch,
            dev: 7,
            ino: topic as u64 + 1,
            publisher: i32::from(publisher),
            slot_count: 4,
            slot_size: 4096,
            stamp_offset: 0,
        };
        let segment = format!("{signpost}.e0");
        self.init_ev(pid, ORMA_EV_FLUX_CHANNEL_INIT, init, &[segment.as_bytes()]);
        let ep = orma_ev_flux_endpoint_init {
            endpoint: ch + 1,
            fingerprint: FP,
            role: if publisher {
                ORMA_FLUX_ROLE_PUBLISHER
            } else {
                ORMA_FLUX_ROLE_SUBSCRIPTION
            },
            lang: 0,
        };
        let fqn = format!("/n{n}");
        let strs = [fqn.as_bytes(), name.as_bytes(), signpost.as_bytes()];
        self.init_ev(pid, ORMA_EV_FLUX_ENDPOINT_INIT, ep, &strs);
    }

    fn inits(&mut self) {
        let p = self.p;
        let ros = |node: &Node| {
            p.topics[node.output] == Tr::Ros || node.inputs.iter().any(|&t| p.topics[t] == Tr::Ros)
        };
        for (n, node) in p.nodes.iter().enumerate().filter(|(_, node)| ros(node)) {
            let e = orma_ev_rcl_node_init {
                node: 0xa0 + n as u64,
                rmw_node: 0,
            };
            let name = format!("n{n}");
            self.init_ev(
                pid(node),
                ORMA_EV_RCL_NODE_INIT,
                e,
                &[name.as_bytes(), b"/"],
            );
        }
        for (n, node) in p.nodes.iter().enumerate() {
            let pid = pid(node);
            for (j, &topic) in node.inputs.iter().enumerate() {
                if p.topics[topic] == Tr::Flux {
                    self.channel(n, flux_sub(n, j), topic, false);
                    continue;
                }
                let h = ros_sub(n, j);
                let e = orma_ev_rcl_topic_init {
                    handle: h,
                    node: 0xa0 + n as u64,
                    rmw_handle: h + 1,
                    queue_depth: 10,
                };
                let name = p.name(topic);
                self.init_ev(pid, ORMA_EV_RCL_SUBSCRIPTION_INIT, e, &[name.as_bytes()]);
                let e = orma_ev_rclcpp_subscription_init {
                    subscription_handle: h,
                    subscription: h + 2,
                };
                self.init_ev(pid, ORMA_EV_RCLCPP_SUBSCRIPTION_INIT, e, &[]);
                let e = orma_ev_callback_added {
                    handle: h + 2,
                    callback: h + 3,
                };
                self.init_ev(pid, ORMA_EV_RCLCPP_SUBSCRIPTION_CALLBACK_ADDED, e, &[]);
            }
            if p.topics[node.output] == Tr::Flux {
                self.channel(n, flux_pub(n), node.output, true);
            } else {
                let e = orma_ev_rcl_topic_init {
                    handle: ros_pub(n),
                    node: 0xa0 + n as u64,
                    rmw_handle: ros_pub(n) + 1,
                    queue_depth: 10,
                };
                let name = p.name(node.output);
                self.init_ev(pid, ORMA_EV_RCL_PUBLISHER_INIT, e, &[name.as_bytes()]);
            }
        }
    }

    /// A publish of node `n` from thread `thread`; a stamp of `None` is new. The time of the
    /// node's last record.
    fn publish(
        &mut self,
        n: usize,
        thread: u32,
        want: u64,
        stamp: Option<u64>,
        parents: Parents,
    ) -> u64 {
        let node = &self.p.nodes[n];
        let (pid, tid, topic) = (pid(node), tid(n, node, thread), node.output);
        let t = self.slot(want);
        let stamp = stamp.unwrap_or_else(|| wall(t));
        let hop = self.rng.range(20, 400) * US;
        let (rec, key, last) = if self.p.topics[topic] == Tr::Ros {
            self.next_ts += 1;
            let ts = self.next_ts;
            let e = orma_ev_publish {
                publisher: ros_pub(n),
                message: 1,
                stamp,
            };
            self.ev(pid, tid, t - 1, ORMA_EV_RCL_PUBLISH, e, &[]);
            let e = orma_ev_rmw_publish_ret {
                rmw_publisher: ros_pub(n) + 1,
                message: 1,
                stamp,
                real_ns: ts as i64,
                duration_ns: 0,
                ret: 0,
                pad: 0,
            };
            (self.ev(pid, tid, t, ORMA_EV_RMW_PUBLISH_RET, e, &[]), ts, t)
        } else {
            self.tickets[topic] += 1;
            let ticket = self.tickets[topic];
            // Preempted after waking the subscribers, mostly briefly.
            let at = if self.rng.chance(self.late_commit) {
                let late = if self.rng.chance(900) {
                    self.rng.range(1, 30) * US
                } else {
                    self.rng.range(1, 5) * MS
                };
                self.slot(t + hop + late)
            } else {
                t
            };
            let e = orma_ev_flux_commit {
                channel: flux_pub(n),
                ticket,
                nbytes: 8,
                stamp,
                slot: 0,
                woke: 1,
            };
            (
                self.ev(pid, tid, at, ORMA_EV_FLUX_COMMIT, e, &[]),
                ticket,
                at,
            )
        };
        self.msgs.push(Msg {
            topic,
            rec,
            stamp,
            wake: t + hop,
            key,
            parents,
        });
        last
    }

    fn take(&mut self, n: usize, j: usize, t: u64, m: usize) -> usize {
        let node = &self.p.nodes[n];
        let (pid, tid) = (pid(node), tid(n, node, 0));
        let (key, stamp) = (self.msgs[m].key, self.msgs[m].stamp);
        let rec = if self.p.topics[node.inputs[j]] == Tr::Ros {
            let e = orma_ev_rmw_take {
                rmw_subscription: ros_sub(n, j) + 1,
                message: 1,
                source_timestamp: key as i64,
                stamp,
                taken: 1,
                pad: 0,
            };
            self.ev(pid, tid, t, ORMA_EV_RMW_TAKE, e, &[])
        } else {
            let e = orma_ev_flux_take {
                channel: flux_sub(n, j),
                ticket: key,
                lost: 0,
                stamp,
                slot: 0,
                pad: 0,
            };
            self.ev(pid, tid, t, ORMA_EV_FLUX_TAKE, e, &[])
        };
        self.takes.push(Take {
            rec,
            msg: m,
            node: n,
            input: j,
        });
        self.takes.len() - 1
    }

    fn callback(&mut self, n: usize, j: usize, t: u64, end: Option<bool>) {
        let node = &self.p.nodes[n];
        let (pid, tid) = (pid(node), tid(n, node, 0));
        let ros = self.p.topics[node.inputs[j]] == Tr::Ros;
        match (ros, end) {
            (true, None) => {
                let e = orma_ev_callback_start {
                    callback: ros_sub(n, j) + 3,
                    is_intra_process: 0,
                    pad: 0,
                };
                self.ev(pid, tid, t, ORMA_EV_CALLBACK_START, e, &[]);
            }
            (true, Some(_)) => {
                let e = orma_ev_handle {
                    handle: ros_sub(n, j) + 3,
                };
                self.ev(pid, tid, t, ORMA_EV_CALLBACK_END, e, &[]);
            }
            (false, None) => {
                let e = orma_ev_flux_callback_start {
                    executor: 0xe000 + n as u64,
                    endpoint: flux_sub(n, j) + 1,
                    entry: j as u32 + 1,
                    pad: 0,
                };
                self.ev(pid, tid, t, ORMA_EV_FLUX_CALLBACK_START, e, &[]);
            }
            (false, Some(delivered)) => {
                let e = orma_ev_flux_callback_end {
                    executor: 0xe000 + n as u64,
                    channel: flux_sub(n, j),
                    entry: j as u32 + 1,
                    delivered: i32::from(delivered),
                };
                self.ev(pid, tid, t, ORMA_EV_FLUX_CALLBACK_END, e, &[b"/flux.seg"]);
            }
        }
    }

    fn source(&mut self, n: usize, captures: &[u64], period: u64) {
        for &c in captures {
            let want = c + self.rng.range(1, period / 4 / US) * US;
            let stamp = self.p.shared.then(|| wall(c));
            self.publish(n, 0, want, stamp, Vec::new());
        }
    }

    fn node(&mut self, n: usize) {
        let p = self.p;
        let node = &p.nodes[n];
        let mut arrivals = Vec::new();
        for (j, &topic) in node.inputs.iter().enumerate() {
            for m in 0..self.msgs.len() {
                if self.msgs[m].topic == topic {
                    arrivals.push((self.msgs[m].wake + self.rng.range(0, 20) * US, j, m));
                }
            }
        }
        arrivals.sort_unstable();
        let ros = p.topics[node.inputs[0]] == Tr::Ros;
        let (mut free, mut pub_free) = (0, 0);
        let mut prev: Option<(usize, usize)> = None;
        let mut exact: [HashMap<u64, usize>; 2] = Default::default();
        let mut latest = None;
        let mut held: [Option<usize>; 2] = [None, None];
        let mut i = 0;
        while i < arrivals.len() {
            let (at, j, m) = arrivals[i];
            i += 1;
            let start = self.slot(at.max(free + US));
            let mut batch = vec![(j, m)];
            // An executor that wakes late takes every frame that came meanwhile.
            if matches!(node.kind, Kind::Join { .. }) {
                while i < arrivals.len() && arrivals[i].0 <= start {
                    batch.push((arrivals[i].1, arrivals[i].2));
                    i += 1;
                }
            }
            let mut got = Vec::new();
            let mut t;
            if ros {
                got.push(self.take(n, j, start, m));
                t = self.slot(start + US);
                self.callback(n, j, t, None);
            } else {
                self.callback(n, j, start, None);
                t = start;
                for &(jj, mm) in &batch {
                    t = self.slot(t + US);
                    got.push(self.take(n, jj, t, mm));
                }
            }
            let tk = got[0];
            let dropped = self.rng.chance(node.drop);
            let mut out: Option<(Option<u64>, Parents)> = None;
            let mut later = None;
            match node.kind {
                Kind::Source => unreachable!(),
                Kind::Sync { keep } => {
                    let stamp = keep.then_some(self.msgs[m].stamp);
                    out = Some((stamp, vec![(node.inputs[0], tk)]));
                }
                Kind::Stamp { lag } => {
                    later = if lag {
                        prev.replace((tk, m))
                    } else {
                        Some((tk, m))
                    };
                }
                Kind::TimeSync => {
                    let s = self.msgs[m].stamp;
                    if let Some(other) = exact[1 - j].remove(&s) {
                        let parents = vec![(node.inputs[j], tk), (node.inputs[1 - j], other)];
                        out = Some((Some(s), parents));
                    } else {
                        exact[j].insert(s, tk);
                    }
                }
                Kind::Latest { trigger } => {
                    if j == trigger {
                        let mut parents = vec![(node.inputs[j], tk)];
                        parents.extend(latest.map(|l| (node.inputs[1 - j], l)));
                        out = Some((None, parents));
                    } else {
                        latest = Some(tk);
                    }
                }
                Kind::Join { stamp } => {
                    for (&(jj, _), &g) in batch.iter().zip(&got) {
                        held[jj] = Some(g);
                    }
                    if let [Some(x), Some(y)] = held {
                        let mut order = [(0, x), (1, y)];
                        self.rng.shuffle(&mut order);
                        for (jj, g) in order {
                            t = self.slot(t + US);
                            let e = orma_ev_flux_callback_input {
                                channel: flux_sub(n, jj),
                                ticket: self.msgs[self.takes[g].msg].key,
                            };
                            let (pid, tid) = (pid(node), tid(n, node, 0));
                            self.ev(pid, tid, t, ORMA_EV_FLUX_CALLBACK_INPUT, e, &[]);
                        }
                        let stamp = [x, y]
                            .get(stamp)
                            .map(|&g| self.msgs[self.takes[g].msg].stamp);
                        out = Some((stamp, vec![(node.inputs[0], x), (node.inputs[1], y)]));
                        held = [None, None];
                    }
                }
            }
            let mut delivered = false;
            if let Some((stamp, parents)) = out.filter(|_| !dropped) {
                let want = t + self.rng.range(100, 8000) * US;
                t = self.publish(n, 0, want, stamp, parents);
                delivered = true;
            }
            let gap = self.rng.range(2, 20) * US;
            let end = self.slot(t + gap);
            self.callback(n, j, end, Some(delivered));
            free = end;
            if let Some((tk, mm)) = later.filter(|_| !dropped) {
                let want = (end + self.rng.range(100, 8000) * US).max(pub_free + US);
                let stamp = self.msgs[mm].stamp;
                pub_free = self.publish(n, 1, want, Some(stamp), vec![(node.inputs[0], tk)]);
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Call {
    until: u64,
    window: bool,
}

struct Run {
    windows: Vec<Window>,
    samples: Vec<Sample>,
    alarms: Vec<ChainAlarm>,
}

/// Before call `i` the model is given the records `feed[i]`, in that order.
fn run(
    specs: &[ChainSpec],
    latest: &[String],
    recs: &[Rec],
    calls: &[Call],
    feed: &[Vec<usize>],
) -> Run {
    let mut m = Model::offline();
    let latest = orma_collectd::model::chain::latest_nodes(latest).unwrap();
    m.set_flows(specs.to_vec(), latest);
    let (mut windows, mut alarms) = (Vec::new(), Vec::new());
    for (call, records) in calls.iter().zip(feed) {
        for &r in records {
            for rec in records::positioned(&recs[r].bytes) {
                m.record(Method::Preload, &rec.unwrap());
            }
        }
        if call.window {
            let mut w = m.window(call.until, call.until + REAL, W, false);
            w.agent.collect_ns = 0;
            windows.push(w);
        } else {
            m.settle(call.until, call.until, call.until + REAL);
        }
        alarms.extend(m.take_alarms());
    }
    Run {
        windows,
        samples: m.take_samples(),
        alarms,
    }
}

#[derive(Default, Debug)]
struct Stats {
    runs: u64,
    lossless: u64,
    shuffled: u64,
    settled: u64,
    late_commits: u64,
    late_delivery: u64,
    lost_takes: u64,
    merges: [u64; 3],
    /// Chain publishes past the first topic, those the model linked, and those the design says
    /// it cannot link though they have an origin.
    outputs: u64,
    linked: u64,
    limited: u64,
    alarms: u64,
    overdue: u64,
    on_time: u64,
}

impl Stats {
    fn add(&mut self, o: &Stats) {
        self.runs += o.runs;
        self.lossless += o.lossless;
        self.shuffled += o.shuffled;
        self.settled += o.settled;
        self.late_commits += o.late_commits;
        self.late_delivery += o.late_delivery;
        self.lost_takes += o.lost_takes;
        for k in 0..3 {
            self.merges[k] += o.merges[k];
        }
        self.outputs += o.outputs;
        self.linked += o.linked;
        self.limited += o.limited;
        self.alarms += o.alarms;
        self.overdue += o.overdue;
        self.on_time += o.on_time;
    }
}

fn check(seed: u64) -> Result<Stats, String> {
    let mut rng = Rng(seed ^ 0x6f72_6d61_6368_6169);
    let p = Pipeline::new(&mut rng);
    let late_commit = if rng.chance(500) {
        rng.range(100, 600)
    } else {
        0
    };
    let loss = if rng.chance(250) {
        rng.range(20, 150)
    } else {
        0
    };
    let shuffle = rng.chance(500);
    let settles = if rng.chance(600) { rng.range(1, 40) } else { 0 };
    let late_procs = if rng.chance(300) { rng.range(1, 2) } else { 0 };
    let mut g = Gen {
        rng: &mut rng,
        p: &p,
        recs: Vec::new(),
        used: BTreeSet::new(),
        init: T0 - 10 * MS,
        msgs: Vec::new(),
        takes: Vec::new(),
        tickets: vec![0; p.topics.len()],
        next_ts: 0,
        late_commit,
    };
    g.inits();
    let frames = g.rng.range(10, 30);
    let period = g.rng.range(15, 60) * MS;
    let captures: Vec<u64> = (0..frames).map(|f| g.slot(T0 + f * period)).collect();
    for n in 0..p.nodes.len() {
        if matches!(p.nodes[n].kind, Kind::Source) {
            g.source(n, &captures, period);
        } else {
            g.node(n);
        }
    }
    for tk in &g.takes {
        let reads_latest =
            matches!(p.nodes[tk.node].kind, Kind::Latest { trigger } if trigger != tk.input);
        if !reads_latest && g.rng.chance(loss) {
            g.recs[tk.rec].lost = true;
        }
    }
    let Gen {
        recs, msgs, takes, ..
    } = g;
    let lost = recs.iter().filter(|r| r.lost).count() as u64;

    // Drawn apart so the seeds above keep the runs they had.
    let mut overdue = Rng(seed ^ 0x6f76_6572_6475_6521);
    let specs: Vec<ChainSpec> = p
        .chains
        .iter()
        .enumerate()
        .map(|(c, topics)| ChainSpec {
            name: format!("c{c}"),
            topics: topics.iter().map(|&t| p.name(t)).collect(),
            mode: ChainMode::Lineage,
            deadline: rng.chance(500).then(|| ChainDeadline {
                deadline_ns: rng.range(1, 40) * MS,
                constraints_ns: (1..topics.len())
                    .map(|_| rng.range(0, 25) as i64 * MS as i64 - MS as i64)
                    .collect(),
                overdue: overdue.chance(600),
            }),
        })
        .collect();
    let latest: Vec<String> = p
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| matches!(n.kind, Kind::Latest { .. }))
        .map(|(i, _)| format!("/n{i}"))
        .collect();

    let last = recs.iter().map(|r| r.t).max().unwrap();
    let mut calls: Vec<Call> = (0..rng.range(0, 4))
        .map(|_| rng.range(T0 / US, last / US) * US + 500)
        .chain([(last / US + 1000) * US + 500])
        .map(|until| Call {
            until,
            window: true,
        })
        .collect();
    for _ in 0..settles {
        let until = rng.range(T0 - 20 * MS, last);
        if calls.iter().all(|c| c.until != until) {
            calls.push(Call {
                until,
                window: false,
            });
        }
    }
    calls.sort_by_key(|c| c.until);
    calls.dedup_by_key(|c| c.until);
    let windows: Vec<usize> = (0..calls.len()).filter(|&i| calls[i].window).collect();
    // Records of a process that come only after the window that covers them.
    let mut late: Vec<(u32, u64, u64, usize)> = Vec::new();
    for _ in 0..late_procs.min(windows.len() as u64 - 1) {
        let w = rng.range(0, windows.len() as u64 - 2) as usize;
        let border = calls[windows[w]].until;
        // Sources may be late by up to one window (6.9): not past the window before.
        let before = w.checked_sub(1).map_or(0, |v| calls[windows[v]].until);
        let pid = 1000 * (rng.range(0, u64::from(p.procs) - 1) as u32 + 1);
        let from = (border - rng.range(1, 300) * MS).max(before);
        late.push((pid, from, border, w));
    }
    let late_window = |r: &Rec| {
        late.iter()
            .find(|l| r.pid == l.0 && r.t > l.1 && r.t <= l.2)
            .map(|l| l.3)
    };
    let mut feed = vec![Vec::new(); calls.len()];
    let mut feed_ref = vec![Vec::new(); windows.len()];
    let mut batch = vec![0; recs.len()];
    let mut late_recs = 0;
    for (r, rec) in recs.iter().enumerate().filter(|(_, r)| !r.lost) {
        let natural = calls.iter().position(|c| c.until >= rec.t).unwrap();
        let (slot, slot_ref) = match late_window(rec) {
            Some(w) => {
                late_recs += 1;
                (windows[w] + 1, w + 1)
            }
            None if shuffle => (rng.range(0, natural as u64) as usize, 0),
            None => (natural, 0),
        };
        feed[slot].push(r);
        feed_ref[slot_ref].push(r);
        batch[r] = (slot..calls.len())
            .find(|&i| calls[i].until >= rec.t)
            .unwrap();
    }
    for f in &mut feed {
        if shuffle {
            rng.shuffle(f);
        } else {
            f.sort_by_key(|&r| recs[r].t);
        }
    }
    for f in &mut feed_ref {
        f.sort_by_key(|&r| recs[r].t);
    }
    // A last window past every deadline, so each check fires.
    calls.push(Call {
        until: calls[calls.len() - 1].until + 100 * MS,
        window: true,
    });
    feed.push(Vec::new());
    feed_ref.push(Vec::new());
    let windows: Vec<usize> = (0..calls.len()).filter(|&i| calls[i].window).collect();
    let lossy = lost > 0 || late_recs > 0;
    let ref_calls: Vec<Call> = windows.iter().map(|&i| calls[i]).collect();
    let mut desc = format!(
        "{p:?}\nlate_commit {late_commit}, lost {lost}, shuffle {shuffle}, late {late:?}\n{calls:?}"
    );
    for (m, x) in msgs.iter().enumerate() {
        let parents: Vec<_> = x
            .parents
            .iter()
            .map(|&(topic, tk)| (topic, takes[tk].msg))
            .collect();
        let r = &recs[x.rec];
        let _ = write!(
            desc,
            "\nmsg {m} topic {} at {} from {parents:?}",
            x.topic, r.t
        );
    }
    let fail = |what: String, desc: &mut String| {
        let _ = write!(desc, "\n{what}");
        Err(std::mem::take(desc))
    };
    let runs = std::panic::catch_unwind(|| {
        let got = run(&specs, &latest, &recs, &calls, &feed);
        (got, run(&specs, &latest, &recs, &ref_calls, &feed_ref))
    });
    let Ok((got, want)) = runs else {
        return fail("the model panicked".into(), &mut desc);
    };

    // The oracle: per chain publish, the true origin and the one the model can know.
    let h = |r: usize| (batch[r], recs[r].t);
    let window_of = |r: usize| calls[..batch[r]].iter().filter(|c| c.window).count();
    let origin = |m: usize, topics: &[usize], k: usize| {
        let (mut cur, mut seen) = (m, true);
        for kk in (1..=k).rev() {
            let Some(&(_, tk)) = msgs[cur].parents.iter().find(|p| p.0 == topics[kk - 1]) else {
                return (None, None);
            };
            let (up, take) = (takes[tk].msg, takes[tk].rec);
            let paired = window_of(msgs[up].rec) <= window_of(take) + 1;
            if recs[take].lost || !paired || h(take).max(h(msgs[up].rec)) >= h(msgs[cur].rec) {
                seen = false;
            }
            cur = up;
        }
        let t0 = recs[msgs[cur].rec].t;
        (Some(t0), seen.then_some(t0))
    };
    let mut stats = Stats {
        runs: 1,
        lossless: u64::from(!lossy),
        shuffled: u64::from(shuffle),
        settled: u64::from(settles > 0),
        late_commits: u64::from(late_commit > 0),
        late_delivery: u64::from(late_recs > 0),
        lost_takes: u64::from(lost > 0),
        alarms: got.alarms.len() as u64,
        ..Stats::default()
    };
    for n in &p.nodes {
        match n.kind {
            Kind::TimeSync => stats.merges[0] += 1,
            Kind::Latest { .. } => stats.merges[1] += 1,
            Kind::Join { .. } => stats.merges[2] += 1,
            _ => {}
        }
    }
    let mut truth = BTreeMap::new();
    let mut rows = vec![vec![(0u64, 0u64); p.chains.len()]; windows.len()];
    for (c, topics) in p.chains.iter().enumerate() {
        for k in 1..topics.len() {
            for (m, msg) in msgs
                .iter()
                .enumerate()
                .filter(|(_, x)| x.topic == topics[k])
            {
                let (o, seen) = origin(m, topics, k);
                truth.insert((c, k, recs[msg.rec].t), (o, seen));
                let row = &mut rows[window_of(msg.rec)][c];
                stats.outputs += 1;
                if seen.is_some() {
                    row.0 += u64::from(k == topics.len() - 1);
                    stats.linked += 1;
                } else {
                    row.1 += 1;
                    stats.limited += u64::from(o.is_some());
                }
            }
        }
    }

    let (want_alarms, early) = alarms(&specs, &p.chains, &msgs, &recs, &truth, &calls, &batch);
    stats.overdue = want_alarms.iter().filter(|a| a.4).count() as u64;
    stats.on_time = early
        .iter()
        .flatten()
        .flatten()
        .map(|e| e.unfinished_on_time + e.stages.iter().map(|s| s.overdue_on_time).sum::<u64>())
        .sum();

    // 1. No wrong link, and none the records cannot give.
    let mut sampled = BTreeSet::new();
    for s in &got.samples {
        let Sample::Chain {
            name,
            step,
            t_source_ns,
            latency_ns,
            ..
        } = s
        else {
            continue;
        };
        // The source's own publish.
        if *step == 0 {
            continue;
        }
        let c: usize = name[1..].parse().unwrap();
        let mut t = t_source_ns + latency_ns;
        // An origin traced after the publish handled later gives latency 0.
        if *latency_ns == 0
            && let Some((&(_, _, at), _)) = truth
                .range((c, *step, 0)..(c, *step, t))
                .find(|(key, v)| v.1 == Some(*t_source_ns) && !sampled.contains(*key))
        {
            t = at;
        }
        let Some(&(o, seen)) = truth.get(&(c, *step, t)) else {
            return fail(format!("sample {s:?} of no publish"), &mut desc);
        };
        if o != Some(*t_source_ns) {
            return fail(format!("wrong origin {s:?}, true {o:?}"), &mut desc);
        }
        if seen.is_none() {
            return fail(
                format!("linked {s:?} though the oracle says it cannot be"),
                &mut desc,
            );
        }
        if !sampled.insert((c, *step, t)) {
            return fail(format!("sample {s:?} twice"), &mut desc);
        }
    }
    // 2. Every output the records can link is linked; without loss that is every one with an origin
    // but those of a commit traced after the taking node's publish.
    for (&(c, k, t), &(o, seen)) in &truth {
        if seen.is_some() && !sampled.contains(&(c, k, t)) {
            let kind = if lossy { "lossy" } else { "lossless" };
            return fail(
                format!("{kind} run: chain c{c} step {k} at {t} not linked, origin {o:?}"),
                &mut desc,
            );
        }
    }
    // 4. Window rows: counts and broken as the oracle has them.
    for (w, (row, window)) in rows.iter().zip(&got.windows).enumerate() {
        for (c, (&(count, broken), chain)) in row.iter().zip(&window.chains).enumerate() {
            if (chain.count, chain.broken) != (count, broken) {
                return fail(
                    format!(
                        "window {w} chain c{c}: count, broken {:?}, oracle {:?}",
                        (chain.count, chain.broken),
                        (count, broken)
                    ),
                    &mut desc,
                );
            }
        }
    }
    // 5. Alarms and the window's early counts as the oracle has them.
    let mut got_alarms: Vec<Alarm> = got.alarms.iter().map(alarm).collect();
    got_alarms.sort_unstable();
    if got_alarms != want_alarms {
        return fail(
            format!("alarms {got_alarms:?}, oracle {want_alarms:?}"),
            &mut desc,
        );
    }
    for (w, (row, window)) in early.iter().zip(&got.windows).enumerate() {
        for (c, (e, chain)) in row.iter().zip(&window.chains).enumerate() {
            if *e != chain.early {
                return fail(
                    format!(
                        "window {w} chain c{c}: early {:?}, oracle {e:?}",
                        chain.early
                    ),
                    &mut desc,
                );
            }
        }
    }
    // 3. Feed order and settle calls change nothing.
    if got.windows != want.windows {
        let w = got
            .windows
            .iter()
            .zip(&want.windows)
            .position(|(a, b)| a != b);
        return fail(
            format!("windows differ from time order, first {w:?}"),
            &mut desc,
        );
    }
    if got.samples != want.samples {
        return fail("samples differ from time order".into(), &mut desc);
    }
    if got.alarms != want.alarms {
        return fail("alarms differ from time order".into(), &mut desc);
    }
    Ok(stats)
}

/// `(chain, stage, source, elapsed, overdue)`.
type Alarm = (String, u32, u64, u64, bool);
/// By `(chain, step, publish time)`, the true origin and the one the records can give.
type Truth = BTreeMap<(usize, usize, u64), (Option<u64>, Option<u64>)>;
/// Where a record is handled: its call and its time.
type At = (usize, u64);

fn alarm(a: &ChainAlarm) -> Alarm {
    (
        a.chain.clone(),
        a.stage,
        a.t_source_ns,
        a.elapsed_ns,
        a.overdue,
    )
}

/// The alarms, sorted, and per window and chain the early counts: from the true origins the
/// records can give (`truth`) and where each record is handled (`batch`, its time).
fn alarms(
    specs: &[ChainSpec],
    chains: &[Vec<usize>],
    msgs: &[Msg],
    recs: &[Rec],
    truth: &Truth,
    calls: &[Call],
    batch: &[usize],
) -> (Vec<Alarm>, Vec<Vec<Option<ChainEarly>>>) {
    let window_of = |b: usize| calls[..b].iter().filter(|c| c.window).count();
    let windows = calls.iter().filter(|c| c.window).count();
    let mut early: Vec<Vec<Option<ChainEarly>>> = (0..windows)
        .map(|_| {
            specs
                .iter()
                .map(|s| {
                    s.deadline.as_ref().map(|d| ChainEarly {
                        deadline_ns: d.deadline_ns,
                        misses: 0,
                        stages: d
                            .constraints_ns
                            .iter()
                            .map(|&constraint_ns| EarlyStage {
                                constraint_ns,
                                alarms: 0,
                                worst_ns: None,
                                overdue: 0,
                                overdue_on_time: 0,
                            })
                            .collect(),
                        unfinished: 0,
                        unfinished_on_time: 0,
                    })
                })
                .collect()
        })
        .collect();
    let mut out = Vec::new();
    for (c, (spec, topics)) in specs.iter().zip(chains).enumerate() {
        let Some(d) = &spec.deadline else {
            continue;
        };
        let last = topics.len() - 1;
        let limit = |k: usize| d.constraints_ns.get(k).copied();
        // The publishes each source's origin reaches, per topic, in the order they are handled.
        let mut reached: BTreeMap<(u64, usize), Vec<(At, u64)>> = BTreeMap::new();
        for x in msgs.iter().filter(|x| topics[1..].contains(&x.topic)) {
            let k = topics.iter().position(|&t| t == x.topic).unwrap();
            let t = recs[x.rec].t;
            if let Some(&(_, Some(t0))) = truth.get(&(c, k, t)) {
                reached
                    .entry((t0, k))
                    .or_default()
                    .push(((batch[x.rec], t), t));
            }
        }
        for v in reached.values_mut() {
            v.sort_unstable();
        }
        let late = |early: &mut [Vec<Option<ChainEarly>>],
                    out: &mut Vec<Alarm>,
                    (k, t0, elapsed): (usize, u64, u64),
                    w: usize,
                    overdue: bool| {
            let e = early[w][c].as_mut().unwrap();
            if k == last {
                e.misses += 1;
                e.unfinished += u64::from(overdue);
                return;
            }
            let s = &mut e.stages[k];
            s.alarms += 1;
            if overdue {
                s.overdue += 1;
            } else {
                s.worst_ns = s.worst_ns.max(Some(elapsed));
            }
            out.push((spec.name.clone(), k as u32, t0, elapsed, overdue));
        };
        let is_late = |k: usize, elapsed: u64| match limit(k) {
            Some(l) => i64::try_from(elapsed).unwrap() > l,
            None => elapsed > d.deadline_ns,
        };
        for x in msgs.iter().filter(|x| x.topic == topics[0]) {
            let (t0, b0) = (recs[x.rec].t, batch[x.rec]);
            if is_late(0, 0) {
                late(&mut early, &mut out, (0, t0, 0), window_of(b0), false);
            }
            for k in 1..=last {
                let pubs = reached.get(&(t0, k)).map_or(&[][..], Vec::as_slice);
                if !d.overdue {
                    for &((b, _), t) in pubs {
                        let elapsed = t.saturating_sub(t0);
                        if is_late(k, elapsed) {
                            late(&mut early, &mut out, (k, t0, elapsed), window_of(b), false);
                        }
                    }
                    continue;
                }
                let after = limit(k).map_or(d.deadline_ns, |l| l.max(0).cast_unsigned());
                let at = t0 + after;
                let fire = (b0..calls.len()).find(|&b| calls[b].until > at);
                let first = pubs.first();
                match (first, fire) {
                    (Some(&(h, t)), fire) if fire.is_none_or(|b| h <= (b, at)) => {
                        let elapsed = t.saturating_sub(t0);
                        if is_late(k, elapsed) {
                            let w = window_of(h.0);
                            late(&mut early, &mut out, (k, t0, elapsed), w, false);
                        }
                    }
                    (_, Some(b)) => {
                        late(&mut early, &mut out, (k, t0, after + 1), window_of(b), true);
                        let Some(&((b, _), t)) = first else {
                            continue;
                        };
                        let elapsed = t.saturating_sub(t0);
                        let e = early[window_of(b)][c].as_mut().unwrap();
                        match (k == last, is_late(k, elapsed)) {
                            (false, true) => {
                                let s = &mut e.stages[k];
                                s.worst_ns = s.worst_ns.max(Some(elapsed));
                            }
                            (false, false) => e.stages[k].overdue_on_time += 1,
                            (true, false) => e.unfinished_on_time += 1,
                            (true, true) => {}
                        }
                    }
                    (_, None) => {}
                }
            }
        }
    }
    out.sort_unstable();
    (out, early)
}

#[test]
fn random_pipelines_link_each_output_to_its_own_source() {
    let env = |k: &str| std::env::var(k).ok().map(|v| v.parse::<u64>().expect(k));
    let seed = env("ORMA_CHAIN_SEED");
    let runs = env("ORMA_CHAIN_RUNS").unwrap_or(if seed.is_some() { 1 } else { RUNS });
    let from = seed.unwrap_or(0);
    // A few threads, each every `n`-th seed; the first failing seed is reported.
    let n = std::thread::available_parallelism().map_or(1, |n| n.get().min(4)) as u64;
    let results: Vec<(Stats, Option<(u64, String)>)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..n)
            .map(|i| {
                scope.spawn(move || {
                    let mut total = Stats::default();
                    for s in (from + i..from + runs).step_by(n as usize) {
                        match check(s) {
                            Ok(st) => total.add(&st),
                            Err(e) => return (total, Some((s, e))),
                        }
                    }
                    (total, None)
                })
            })
            .collect();
        workers.into_iter().map(|w| w.join().unwrap()).collect()
    });
    let mut total = Stats::default();
    for (st, _) in &results {
        total.add(st);
    }
    if let Some((s, e)) = results.into_iter().filter_map(|r| r.1).min_by_key(|f| f.0) {
        eprintln!("ORMA_CHAIN_SEED={s}\n{e}");
        panic!(
            "ORMA_CHAIN_SEED={s}: {}",
            e.lines().last().unwrap_or_default()
        );
    }
    eprintln!("{total:?}");
    if runs >= RUNS {
        assert!(total.lossless > 0 && total.lossless < total.runs);
        assert!(total.late_commits > 0 && total.late_delivery > 0 && total.lost_takes > 0);
        assert!(total.shuffled > 0 && total.settled > 0 && total.alarms > 0);
        assert!(total.overdue > 0 && total.on_time > 0);
        assert!(total.merges.iter().all(|&m| m > 0) && total.limited > 0);
    }
}

// Seeds that found model bugs; they hold only while the generator draws as it does now.

/// A commit traced late was handled before a publish of its subscriber that came a window late:
/// the sample's latency went below zero.
#[test]
fn seed_501_an_origin_traced_after_the_publish() {
    check(501).unwrap();
}

/// Both takes a join named were lost: its publish went on by stamp from an older frame.
#[test]
fn seed_1615_a_join_whose_takes_were_lost_does_not_guess() {
    check(1615).unwrap();
}
