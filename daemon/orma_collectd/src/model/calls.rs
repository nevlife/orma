//! CUDA driver calls, DDS writes, futex waits and spans (design 20.1, 20.2, 20.4, 20.5).

use std::collections::BTreeMap;

use orma_common::events::{
    ORMA_CUDA_ALLOC, ORMA_CUDA_ALLOC_HOST, ORMA_CUDA_DEVICE, ORMA_CUDA_FREE, ORMA_CUDA_FREE_HOST,
    ORMA_CUDA_GRAPH_LAUNCH, ORMA_CUDA_HOST, ORMA_CUDA_HOST_REGISTER, ORMA_CUDA_HOST_UNREGISTER,
    ORMA_CUDA_LAUNCH, ORMA_CUDA_MEMCPY, ORMA_CUDA_MEMCPY_ASYNC, ORMA_CUDA_SYNC_CTX,
    ORMA_CUDA_SYNC_EVENT, ORMA_CUDA_SYNC_STREAM, ORMA_CUDA_UNSEEN, ORMA_DDS_CYCLONE_READER,
    ORMA_DDS_CYCLONE_RELIABLE, orma_ev_cuda_call,
};
use orma_proto::msg::CopyKind;

use super::gaps::Gaps;
use super::*;

/// Open spans per thread: a begin whose end never comes (a C caller returning early) would
/// otherwise grow the stack for as long as the thread lives.
const SPAN_DEPTH: usize = 64;

/// Ranges per table and process (design 20.1.1).
const RANGES_MAX: usize = 65536;

/// How long a reliable Cyclone writer's skipped sample may still come by retransmission before
/// it counts as lost (design 20.15.4).
const RETRANSMIT_WAIT_NS: u64 = 1_000_000_000;

/// How long a skipped publication number may still come from another thread of the subscription's
/// executor: the takes are in order, their records need not be (design 20.16.4).
const REORDER_WAIT_NS: u64 = 100_000_000;

/// A Cyclone proxy writer as one process receives it (design 20.15.4).
pub(super) struct CycloneWriter {
    topic: String,
    reliable: bool,
    gaps: Gaps,
}

/// What one subscription took from one publisher.
pub(super) struct Taken {
    sub: SubKey,
    gaps: Gaps,
}

/// The pinned and device ranges a process's memory calls made, start to length, to tell the
/// memory of its copies (design 20.1.1).
#[derive(Default)]
pub(super) struct CudaMem {
    pinned: BTreeMap<u64, u64>,
    device: BTreeMap<u64, u64>,
    pub(super) unseen: bool,
    pub(super) ranges_full: u64,
}

fn within(ranges: &BTreeMap<u64, u64>, at: u64) -> bool {
    ranges
        .range(..=at)
        .next_back()
        .is_some_and(|(start, len)| at - start < *len)
}

/// The kinds by how much they say about a copy: one pageable side makes it pageable.
fn rank(k: CopyKind) -> u8 {
    match k {
        CopyKind::Pageable => 3,
        CopyKind::Unknown => 2,
        CopyKind::Pinned => 1,
        CopyKind::Device => 0,
    }
}

impl CudaMem {
    fn add(&mut self, device: bool, at: u64, len: u64) {
        let ranges = if device {
            &mut self.device
        } else {
            &mut self.pinned
        };
        if at == 0 {
            return;
        }
        if ranges.len() >= RANGES_MAX && !ranges.contains_key(&at) {
            self.ranges_full += 1;
            self.unseen = true;
            return;
        }
        ranges.insert(at, len);
    }

    fn remove(&mut self, device: bool, at: u64) {
        if device {
            self.device.remove(&at);
        } else {
            self.pinned.remove(&at);
        }
    }

    fn side(&self, memory: u32, at: u64) -> CopyKind {
        match memory {
            ORMA_CUDA_DEVICE => CopyKind::Device,
            _ if within(&self.pinned, at) => CopyKind::Pinned,
            ORMA_CUDA_HOST if self.unseen => CopyKind::Unknown,
            ORMA_CUDA_HOST => CopyKind::Pageable,
            _ if within(&self.device, at) => CopyKind::Device,
            _ => CopyKind::Unknown,
        }
    }

    fn kind(&self, c: &orma_ev_cuda_call) -> CopyKind {
        let dst = self.side(c.sides & 0xf, c.dst);
        let src = self.side(c.sides >> 4 & 0xf, c.src);
        if rank(dst) >= rank(src) { dst } else { src }
    }

    pub(super) fn pinned_bytes(&self) -> u64 {
        self.pinned.values().sum()
    }

    /// A memory call's change to the tables; a failed one changes nothing.
    fn track(&mut self, c: &orma_ev_cuda_call) {
        match c.api {
            ORMA_CUDA_ALLOC => self.add(true, c.dst, c.bytes),
            ORMA_CUDA_ALLOC_HOST | ORMA_CUDA_HOST_REGISTER => self.add(false, c.dst, c.bytes),
            ORMA_CUDA_FREE => self.remove(true, c.dst),
            ORMA_CUDA_FREE_HOST | ORMA_CUDA_HOST_UNREGISTER => self.remove(false, c.dst),
            _ => {}
        }
    }
}

impl Model {
    /// A call that returned inside a callback is that callback's.
    pub(super) fn cuda_call(&mut self, pid: u32, tid: u32, c: &orma_ev_cuda_call) {
        let (api, duration) = (c.api, c.duration_ns);
        let p = self.proc_mut(pid);
        p.cuda = true;
        p.cuda_mem.unseen |= c.sides & ORMA_CUDA_UNSEEN != 0;
        if c.result == 0 {
            p.cuda_mem.track(c);
        }
        let copy = matches!(api, ORMA_CUDA_MEMCPY | ORMA_CUDA_MEMCPY_ASYNC);
        let kind = copy.then(|| p.cuda_mem.kind(c));
        let launch = matches!(api, ORMA_CUDA_LAUNCH | ORMA_CUDA_GRAPH_LAUNCH);
        let copied = if copy { c.bytes } else { 0 };
        let sync = matches!(
            api,
            ORMA_CUDA_SYNC_STREAM | ORMA_CUDA_SYNC_CTX | ORMA_CUDA_SYNC_EVENT
        );
        let w = self.win.cuda.entry(pid).or_default();
        w.calls += 1;
        w.launches += u64::from(launch);
        w.memcpy_bytes += copied;
        w.allocs += u64::from(matches!(api, ORMA_CUDA_ALLOC | ORMA_CUDA_ALLOC_HOST));
        w.errors += u64::from(c.result != 0);
        if sync {
            w.sync.add(duration);
        }
        if let Some(kind) = kind {
            let k = &mut w.copies[kind as usize];
            k.calls += 1;
            k.bytes += c.bytes;
            if api == ORMA_CUDA_MEMCPY {
                k.sync_bytes += c.bytes;
                k.sync_ns += duration;
            } else {
                k.async_calls += 1;
                k.async_ns += duration;
            }
        }
        match api {
            ORMA_CUDA_HOST_REGISTER => {
                w.registers += 1;
                w.register.add(duration);
            }
            ORMA_CUDA_HOST_UNREGISTER => w.unregisters += 1,
            ORMA_CUDA_ALLOC_HOST => w.host_allocs += 1,
            ORMA_CUDA_FREE_HOST => w.host_frees += 1,
            _ => {}
        }
        let Some(f) = self
            .threads
            .get_mut(&(pid, tid))
            .and_then(|th| th.stack.last_mut())
        else {
            return;
        };
        f.cuda_ns += duration;
        if sync {
            f.cuda_sync_ns += duration;
        }
        let cb = f.cb;
        let c = &mut self.win.cbs.entry(cb).or_default().cuda;
        c.calls += 1;
        c.launches += u64::from(launch);
        c.memcpy_bytes += copied;
        c.ns += duration;
        if sync {
            c.sync_ns += duration;
        }
    }

    /// A wait that began before the callback counts from the callback's start.
    pub(super) fn futex_wait(&mut self, pid: u32, tid: u32, t: u64, duration: u64) {
        self.win
            .threads
            .entry((pid, tid))
            .or_default()
            .futex
            .add(duration);
        if let Some(f) = self.thread(pid, tid).stack.last_mut() {
            let inside = duration.min(t.saturating_sub(f.t));
            f.futex_ns += inside;
            let cb = f.cb;
            self.win.cbs.entry(cb).or_default().futex += inside;
        }
    }

    pub(super) fn dds_write(&mut self, pid: u32, tid: u32, t: u64, duration: u64) {
        let th = self.thread(pid, tid);
        match th.dds_topic.take() {
            Some(topic) => self.dds_pair(pid, tid, topic, t, duration),
            None => th.dds_write = Some((t, duration)),
        }
    }

    /// The topic of the publish inside the current `rcl_publish`, for its DDS write.
    pub(super) fn dds_publish(&mut self, pid: u32, tid: u32, topic: TopicIx) {
        let th = self.thread(pid, tid);
        match th.dds_write.take() {
            Some((t, duration)) => self.dds_pair(pid, tid, topic, t, duration),
            None => th.dds_topic = Some(topic),
        }
    }

    fn dds_pair(&mut self, pid: u32, tid: u32, topic: TopicIx, t: u64, duration: u64) {
        let from = self.threads.get(&(pid, tid)).and_then(|th| th.pub_from);
        let w = self.win.topics.entry(topic).or_default();
        w.dds_write.add(duration);
        let start = t.saturating_sub(duration);
        let pre = from.filter(|f| *f <= start).map(|f| start - f);
        if let Some(pre) = pre {
            w.pub_to_dds.add(pre);
        }
        if self.samples.is_some() {
            let topic = self.topic_id(topic);
            self.sample(Sample::Publish {
                topic,
                pid,
                tid,
                t_ns: t,
                pub_to_dds_ns: pre,
                dds_write_ns: duration,
            });
        }
    }

    /// By the rcl subscription whose init followed the reader's constructor on its thread. A loss
    /// of a reader made before orma saw it is left out (design 20.15).
    pub(super) fn dds_loss(&mut self, pid: u32, object: u64, history: bool, count: u64) {
        let Some(ep) = self
            .dds_objects
            .get(&(pid, object))
            .and_then(|h| self.subs.get(&(pid, *h)))
            .copied()
        else {
            return;
        };
        let sub = SubKey {
            topic: ep.topic,
            owner: self.owner(pid, Some(ep.node)),
        };
        let w = self.win.subs.entry(sub).or_default();
        if history {
            w.history_evicted += count;
        } else {
            w.transport_lost += count;
        }
    }

    /// A Cyclone reader waits for the rcl subscription its thread inits next; a writer's topic
    /// names the subscriptions of the process its losses go to (design 20.15.4).
    pub(super) fn dds_endpoint(
        &mut self,
        pid: u32,
        tid: u32,
        object: u64,
        kind: u32,
        topic: String,
    ) {
        if kind == ORMA_DDS_CYCLONE_READER {
            self.cyclone_made.insert((pid, tid), topic);
            return;
        }
        let w = CycloneWriter {
            topic,
            reliable: kind == ORMA_DDS_CYCLONE_RELIABLE,
            gaps: Gaps::default(),
        };
        self.cyclone_writers.insert((pid, object), w);
    }

    /// The sequence numbers a writer skipped between the samples its defragmenter completed are
    /// lost to every reader of the topic in the process: they share the writer's receive path. A
    /// best-effort writer's skip is final (a later sample is too old to deliver); a reliable
    /// writer's counts once no retransmission filled it for `RETRANSMIT_WAIT_NS`, so one
    /// declared gone by the writer counts, but late, and one still pending at the end not at
    /// all.
    pub(super) fn dds_sample(&mut self, pid: u32, t: u64, object: u64, seq: u64) {
        let Some(w) = self.cyclone_writers.get_mut(&(pid, object)) else {
            return;
        };
        let wait = if w.reliable { RETRANSMIT_WAIT_NS } else { 0 };
        let lost = if self.broken.contains(pid) {
            w.gaps.restart(seq);
            0
        } else {
            w.gaps.next(t, seq, wait)
        };
        if lost == 0 {
            return;
        }
        let key = (pid, w.topic.clone());
        for sub in self.cyclone_readers.get(&key).into_iter().flatten() {
            self.win.subs.entry(*sub).or_default().transport_lost += lost;
        }
    }

    /// A take and its publication number, by the subscription and the publisher's gid: a restarted
    /// publisher has another gid and begins without a gap (design 20.16.4).
    pub(super) fn take_seq(&mut self, pid: u32, t: u64, rmw: u64, seq: u64, publisher: [u64; 2]) {
        let Some((topic, node)) = self.rmw_subscription(pid, rmw) else {
            return;
        };
        let owner = self.owner(pid, node);
        let sub = SubKey { topic, owner };
        self.known_subs.insert(sub);
        let taken = self
            .taken
            .entry((pid, rmw, publisher))
            .or_insert_with(|| Taken {
                sub,
                gaps: Gaps::default(),
            });
        taken.sub = sub;
        let lost = if self.broken.contains(pid) {
            taken.gaps.restart(seq);
            0
        } else {
            taken.gaps.next(t, seq, REORDER_WAIT_NS)
        };
        let w = self.win.subs.entry(sub).or_default();
        w.seq_takes += 1;
        w.seq_lost += lost;
        self.numbered.insert(sub);
    }

    /// Counts the skipped numbers no take brought in time, without waiting for the next take.
    pub(super) fn expire_taken(&mut self, now: u64) {
        for taken in self.taken.values_mut() {
            let lost = taken.gaps.expire(now, REORDER_WAIT_NS);
            if lost > 0 {
                self.win.subs.entry(taken.sub).or_default().seq_lost += lost;
            }
        }
    }

    fn rmw_subscription(&self, pid: u32, rmw: u64) -> Option<(TopicIx, Option<u64>)> {
        self.rmw_subs
            .get(&(pid, rmw))
            .and_then(|rcl| self.subs.get(&(pid, *rcl)))
            .map(|ep| (ep.topic, Some(ep.node)))
            .or_else(|| self.rmw_topics.get(&(pid, rmw)).map(|&tp| (tp, None)))
    }

    /// Attached by the handle the call took, so a call whose point inside went unseen still
    /// counts. A take that took nothing is not a message's take and is left out.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn rmw_call(
        &mut self,
        pid: u32,
        tid: u32,
        t: u64,
        handle: u64,
        duration: u64,
        take: bool,
        taken: bool,
    ) {
        let (rmw_eps, eps) = if take {
            (&self.rmw_subs, &self.subs)
        } else {
            (&self.rmw_pubs, &self.pubs)
        };
        let Some((topic, node)) = rmw_eps
            .get(&(pid, handle))
            .and_then(|rcl| eps.get(&(pid, *rcl)))
            .map(|ep| (ep.topic, Some(ep.node)))
            .or_else(|| self.rmw_topics.get(&(pid, handle)).map(|&tp| (tp, None)))
        else {
            return;
        };
        let subscription = if take {
            if !taken {
                return;
            }
            let sub = SubKey {
                topic,
                owner: self.owner(pid, node),
            };
            self.win.subs.entry(sub).or_default().rmw_take.add(duration);
            Some(sub)
        } else {
            let w = self.win.topics.entry(topic).or_default();
            w.rmw_publish.add(duration);
            None
        };
        if self.samples.is_some() {
            let s = Sample::RmwCall {
                topic: self.topic_id(topic),
                subscription: subscription.map(|s| self.sub_id(&s)),
                pid,
                tid,
                t_ns: t,
                ns: duration,
            };
            self.sample(s);
        }
    }

    pub(super) fn span_begin(&mut self, pid: u32, tid: u32, t: u64, key: u64, name: String) {
        let th = self.thread(pid, tid);
        let cb = th.stack.last().map(|f| f.cb);
        let parent = th.spans.last().map(|s| s.id.clone()).unwrap_or_default();
        let cb_id = cb.map(|k| self.cb_id(&k)).unwrap_or_default();
        // The key tells apart two begins of one name in one callback: another string at
        // another call site.
        let id = format!(
            "span:{pid}:{}:{name}@{key:x}#{cb_id}#{parent}",
            self.starttime(pid)
        );
        let spans = &mut self.thread(pid, tid).spans;
        if spans.len() == SPAN_DEPTH {
            spans.remove(0);
        }
        spans.push(OpenSpan {
            key,
            id,
            name,
            cb,
            t,
        });
    }

    /// An end with no begin open on its thread is dropped.
    pub(super) fn span_end(&mut self, pid: u32, tid: u32, t: u64, key: u64) {
        let spans = &mut self.thread(pid, tid).spans;
        let Some(pos) = spans.iter().rposition(|s| s.key == key) else {
            return;
        };
        spans.truncate(pos + 1);
        let s = spans.pop().expect("found above");
        let parent = spans.last().map(|p| p.id.clone());
        let d = t.saturating_sub(s.t);
        self.win
            .spans
            .entry(s.id.clone())
            .or_insert_with(|| SpanWin {
                pid,
                name: s.name,
                cb: s.cb,
                parent,
                dur: LatAcc::default(),
            })
            .dur
            .add(d);
        self.sample(Sample::Span {
            id: s.id,
            duration_ns: d,
        });
    }
}
