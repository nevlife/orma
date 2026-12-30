//! The one state of orma-collectd: clients, the monitoring selection, the
//! recordings and the sources. Client threads, the ormad thread and the tick share it under one
//! lock.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::SyncSender;
use std::time::Duration;

use orma_common::catalog;
use orma_common::events::{ORMA_EV_FUTEX_WAIT, ORMA_EV_SCHED_SWITCH, ORMA_EV_SCHED_WAKEUP};
use orma_common::shm::{
    ORMA_OPTION_DDS, ORMA_OPTION_GPU, ORMA_OPTION_LOSS, ORMA_OPTION_MALLOC, ORMA_OPTION_RMW,
};
use orma_proto::Ingest;
use orma_proto::frame;
use orma_proto::msg::*;
use orma_proto::records::{self, RecordError};
use regex::Regex;

use super::{Config, Exit, Model};
use crate::devices::Devices;
use crate::devices::power::Rapl;
use crate::devices::usage::Sampler;
use crate::guard::{self, Cleanup, Guard};
use crate::model::{chain, procfs};
use crate::names::{Known, Names};
use crate::record::replay::Replay;
use crate::record::{self, Active, Context, show};
use crate::sources::ormad::{self, Plan, Sel};
use crate::sources::shm::{Change, Shm, ShmFile};
use crate::sys;

mod lives;
mod lttng;

const SEC: u64 = 1_000_000_000;
const SCAN_EVERY_NS: u64 = SEC;
const RECENT: usize = 16;
/// How long after its time stamp a preload record may still be missing from its ring: the writer
/// can be preempted between the two.
const SETTLE_NS: u64 = 1_000_000;
const DRAIN_AGAIN: Duration = Duration::from_millis(20);
/// The longest an ending recording waits for ormad's records.
const FLUSH_WAIT_NS: u64 = 2_000_000_000;

/// ormad's records of ending recordings: asked for, then in or given up on.
#[derive(Clone, Copy, PartialEq)]
enum Flush {
    Idle,
    Waiting { id: u64, until_ns: u64 },
    Done,
}

/// A client's `selfcheck` whose reply waits for ormad's answer to request `ormad_id`.
struct Selfcheck {
    ormad_id: u64,
    client: u64,
    id: u64,
}

pub(super) struct Client {
    tx: SyncSender<Arc<Vec<u8>>>,
    stream: UnixStream,
    hello: Option<Hello>,
    window: bool,
    event_line: bool,
    host: bool,
    chain_alarm: bool,
    replays: BTreeMap<String, Replay>,
}

pub struct Core {
    config: Config,
    ingest: Box<dyn Model>,
    guard: Option<Guard>,
    clients: BTreeMap<u64, Client>,
    next_client: u64,
    seq: u64,

    window_s: f64,
    selection: Selection,
    /// The selection's name targets, and the pids it named itself.
    names: Option<(Names, Vec<u32>)>,
    method_by_pid: BTreeMap<String, Method>,
    /// The pids whose method `settle_selection` chose, not the client.
    settled: BTreeSet<u32>,
    bandwidth: bool,
    sched: bool,
    malloc: bool,
    pss: bool,
    gpu: bool,
    dds: bool,
    rmw: bool,
    loss: bool,
    /// The last plan's `loss`.
    loss_probes: Sel,
    futex: bool,
    chains: Vec<ChainSpec>,
    latest_nodes: Vec<String>,

    active: Vec<Active>,
    finished: VecDeque<Recording>,
    next_record: u64,
    next_replay: u64,

    shm: Shm,
    ormad: OrmadLink,
    ormad_stream: Option<UnixStream>,
    ormad_sent: Plan,
    ormad_window: Option<OrmadWindow>,
    ormad_flush: Flush,
    ormad_selfchecks: Vec<Selfcheck>,
    next_ormad_id: u64,
    lttng: LttngState,
    sessions: Vec<String>,
    next_session: u64,
    lt: lttng::Src,

    window_seq: u64,
    window_start: u64,
    /// Neither monitoring nor recording since the last window.
    unused: bool,
    last_window: Option<Window>,
    lives: lives::Lives,
    last_hists: BTreeMap<String, BTreeMap<String, Hist>>,
    cpu_prev: (u64, u64),
    scanned_at: u64,
    idle_since: Option<u64>,
    uid: u32,
    host: Host,
    devices: Devices,
    /// The `host` stream's own samples, apart from the windows'.
    usage: Sampler,
    usage_at: u64,
    realtime: sys::RealtimeSteps,
}

fn reply(id: u64, body: ReplyBody) -> ServerMessage {
    ServerMessage::Reply(Reply { id, ok: true, body })
}

fn ok(id: u64) -> ServerMessage {
    reply(id, ReplyBody::Empty {})
}

fn bad(id: u64, message: impl Into<String>) -> ServerMessage {
    ServerMessage::Error(ErrorMessage::new(Some(id), code::BAD_REQUEST, message))
}

fn selection_sel(selection: &Selection) -> Sel {
    if selection.all {
        Sel::All
    } else {
        Sel::pids(selection.pids.iter().copied())
    }
}

/// Hands a batch of positioned records to the model and, in runs of one pid, to every recording
/// that takes that pid by `method`. Scheduler and futex records go only to recordings that asked
/// for them: ormad switches those probes on for a pid when any client wants them.
fn deliver(
    ingest: &mut dyn Ingest,
    active: &mut [Active],
    method: Method,
    entity: &mut dyn FnMut(u32) -> String,
    batch: &[u8],
    now_ns: u64,
) -> Result<(), RecordError> {
    let mut flush = |(pid, event): (u32, u16), run: &[u8], n: u64| {
        let id = entity(pid);
        for r in active.iter_mut() {
            let asked = match event {
                ORMA_EV_SCHED_SWITCH => r.options().sched == Some(true),
                ORMA_EV_FUTEX_WAIT => r.options().futex == Some(true),
                _ => true,
            };
            if asked && r.takes(pid, method) {
                r.append_events(&id, run, n, now_ns);
            }
        }
    };
    let (mut at, mut start, mut n, mut run) = (0, 0, 0, None);
    for record in records::positioned(batch) {
        let record = record?;
        ingest.record(method, &record);
        // Runs split by what a recording must have asked for.
        let class = match record.header.event {
            ORMA_EV_SCHED_SWITCH | ORMA_EV_SCHED_WAKEUP => ORMA_EV_SCHED_SWITCH,
            ORMA_EV_FUTEX_WAIT => ORMA_EV_FUTEX_WAIT,
            _ => 0,
        };
        if run != Some((record.pid, class)) {
            if let Some(r) = run {
                flush(r, &batch[start..at], n);
            }
            (start, n, run) = (at, 0, Some((record.pid, class)));
        }
        n += 1;
        at += size_of::<orma_common::events::orma_position>() + record.header.len as usize;
    }
    if let Some(r) = run {
        flush(r, &batch[start..at], n);
    }
    Ok(())
}

impl Core {
    pub(super) fn new(config: Config, ingest: Box<dyn Model>, guard: Option<Guard>) -> Core {
        let now = sys::mono_ns();
        let uid = sys::uid();
        let shm = Shm::new(config.shm_dir.clone(), uid);
        let lttng = if config.lttng {
            LttngState::Available
        } else {
            LttngState::Absent
        };
        Core {
            config,
            ingest,
            guard,
            clients: BTreeMap::new(),
            next_client: 1,
            seq: 0,
            window_s: 1.0,
            selection: Selection {
                all: true,
                pids: Vec::new(),
                ..Default::default()
            },
            names: None,
            method_by_pid: BTreeMap::new(),
            settled: BTreeSet::new(),
            bandwidth: false,
            sched: true,
            malloc: false,
            pss: false,
            gpu: false,
            dds: false,
            rmw: false,
            loss: false,
            loss_probes: Sel::None,
            futex: false,
            chains: Vec::new(),
            latest_nodes: Vec::new(),
            active: Vec::new(),
            finished: VecDeque::new(),
            next_record: 1,
            next_replay: 1,
            shm,
            ormad: OrmadLink::Absent,
            ormad_stream: None,
            ormad_sent: Plan::default(),
            ormad_window: None,
            ormad_flush: Flush::Idle,
            ormad_selfchecks: Vec::new(),
            next_ormad_id: 1,
            lttng,
            sessions: Vec::new(),
            next_session: 1,
            lt: lttng::Src::default(),
            window_seq: 0,
            window_start: now,
            unused: true,
            last_window: None,
            lives: lives::Lives::default(),
            last_hists: BTreeMap::new(),
            cpu_prev: (sys::cpu_ns(), now),
            scanned_at: now,
            idle_since: None,
            uid,
            host: Host {
                hostname: sys::hostname(),
                kernel: sys::proc_text("/proc/sys/kernel/osrelease"),
                arch: std::env::consts::ARCH.into(),
                cpus: crate::host::cpus(&std::fs::read_to_string("/proc/stat").unwrap_or_default()),
            },
            devices: Devices::new("/"),
            usage: Sampler::new("/"),
            usage_at: now,
            realtime: sys::RealtimeSteps::new().expect("timerfd"),
        }
    }

    /// Marks recordings a dead orma-collectd left as truncated, destroys its `LTTng` sessions,
    /// and opens the shared memory files, which lowers their `armed`.
    pub(super) fn startup(&mut self) {
        let list = std::fs::read_to_string(self.config.active_list()).unwrap_or_default();
        for dir in list.lines().filter(|l| !l.is_empty()) {
            match show::recover(Path::new(dir)) {
                Ok(meta) => {
                    let limits = Limits {
                        max_duration_s: meta.options.max_duration_s.unwrap_or(0),
                        max_bytes: meta.options.max_bytes.unwrap_or(0),
                        disk_floor_bytes: 0,
                    };
                    let summary = record::summary(&meta, Path::new(dir), limits, meta.bytes, 0);
                    self.finished.push_front(summary);
                }
                Err(e) => eprintln!("orma-collectd: {dir}: {e}"),
            }
        }
        self.write_active_list();
        if self.lttng == LttngState::Available {
            for name in guard::sweep_sessions(&self.config.lttng_home()) {
                eprintln!("orma-collectd: destroyed LTTng session {name} of a dead orma-collectd");
            }
        }
        self.lttng_start();
        self.scan(sys::mono_ns());
        self.refresh();
    }

    pub(super) fn client_add(&mut self, tx: SyncSender<Arc<Vec<u8>>>, stream: UnixStream) -> u64 {
        let id = self.next_client;
        self.next_client += 1;
        self.clients.insert(
            id,
            Client {
                tx,
                stream,
                hello: None,
                window: false,
                event_line: false,
                host: false,
                chain_alarm: false,
                replays: BTreeMap::new(),
            },
        );
        id
    }

    pub(super) fn client_remove(&mut self, id: u64) {
        if let Some(c) = self.clients.remove(&id) {
            let _ = c.stream.shutdown(Shutdown::Read);
            if c.hello.is_some() {
                self.refresh();
            }
        }
    }

    pub(super) fn said_hello(&self, id: u64) -> bool {
        self.clients.get(&id).is_some_and(|c| c.hello.is_some())
    }

    pub(super) fn sender(&self, id: u64) -> Option<SyncSender<Arc<Vec<u8>>>> {
        self.clients.get(&id).map(|c| c.tx.clone())
    }

    fn push(&mut self, id: u64, bytes: Arc<Vec<u8>>) {
        let Some(c) = self.clients.get(&id) else {
            return;
        };
        // A client that does not keep up is dropped rather than stalling the recorder.
        if c.tx.try_send(bytes).is_err() {
            let _ = c.stream.shutdown(Shutdown::Both);
            self.client_remove(id);
        }
    }

    pub(super) fn send(&mut self, id: u64, message: &ServerMessage) {
        self.push(id, Arc::new(frame::encode_json(message)));
    }

    fn broadcast(&mut self, message: &ServerMessage, to: fn(&Client) -> bool) {
        let bytes = Arc::new(frame::encode_json(message));
        let ids: Vec<u64> = self
            .clients
            .iter()
            .filter(|(_, c)| c.hello.is_some() && to(c))
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.push(id, Arc::clone(&bytes));
        }
    }

    fn state(&mut self) -> State {
        self.seq += 1;
        let now = sys::mono_ns();
        let mut recordings: Vec<Recording> = self.active.iter().map(|r| r.summary(now)).collect();
        recordings.extend(self.finished.iter().cloned());
        State {
            seq: self.seq,
            sources: Sources {
                ormad: self.ormad,
                lttng: self.lttng,
                preload_processes: self.shm.files.values().filter(|f| f.preload()).count() as u32,
            },
            monitor: Monitor {
                running: self.monitoring() || !self.active.is_empty(),
                window_s: self.window_s,
                selection: self.selection.clone(),
                method_by_pid: self.method_by_pid.clone(),
                bandwidth: self.bandwidth,
                sched: self.sched,
                malloc: self.malloc,
                pss: self.pss,
                gpu: self.gpu,
                dds: self.dds,
                futex: self.futex,
                rmw: self.rmw,
                loss: self.loss,
                chains: self.chains.clone(),
                latest_nodes: self.latest_nodes.clone(),
            },
            recordings,
            lives: self.lives.list(),
            lives_dropped: self.lives.dropped,
        }
    }

    fn broadcast_state(&mut self) {
        let state = ServerMessage::State(self.state());
        self.broadcast(&state, |_| true);
    }

    /// A line per chain stage whose start came after its constraint in the window (design
    /// 20.14), or with `overdue` had not come by then (20.22). The model checks each publish and
    /// each constraint; this reports the window's counts and the latest start.
    fn early_lines(&mut self, chains: &[Chain]) {
        let us = |ns: i128| format!("{:.1} us", ns as f64 / 1e3);
        for c in chains {
            let Some(e) = &c.early else {
                continue;
            };
            for (k, s) in e.stages.iter().enumerate().filter(|(_, s)| s.alarms > 0) {
                let mut more = String::new();
                if s.overdue > 0 {
                    more = format!(", {} overdue with no start by then", s.overdue);
                }
                if s.overdue_on_time > 0 {
                    let n = s.overdue_on_time;
                    more += &format!(", {n} overdue that started in time but were recorded late");
                }
                if let Some(w) = s.worst_ns {
                    more += &format!(", the latest at {}", us(w.into()));
                }
                let text = format!(
                    "chain {} stage {k} ({} -> {}): {} started more than {} after the source{more}; \
                     deadline {}",
                    c.name,
                    c.topics[k],
                    c.topics[k + 1],
                    s.alarms,
                    us(s.constraint_ns.into()),
                    us(e.deadline_ns.into())
                );
                self.event_line(Level::Warn, "chain_early_miss", text, Vec::new());
            }
        }
    }

    fn event_line(&mut self, level: Level, kind: &str, text: String, ids: Vec<String>) {
        let line = EventLine {
            t_real_ns: sys::real_ns(),
            level,
            kind: kind.into(),
            text,
            ids,
        };
        self.send_line(line);
    }

    /// An event line to its clients and into each recording (design 20.17.3).
    fn send_line(&mut self, line: EventLine) {
        for r in &mut self.active {
            r.append_line(&line);
        }
        self.broadcast(&ServerMessage::EventLine(line), |c| c.event_line);
    }

    /// Someone watches windows or chain alarms: a client that only asks for state or recordings
    /// costs the observed processes nothing.
    fn monitoring(&self) -> bool {
        self.clients
            .values()
            .any(|c| c.hello.is_some() && (c.window || c.chain_alarm))
    }

    fn send_alarms(&mut self) {
        for alarm in self.ingest.take_alarms() {
            self.broadcast(&ServerMessage::ChainAlarm(alarm), |c| c.chain_alarm);
        }
    }

    /// Whether chain alarms go out before the window closes: a client takes them, a chain has a
    /// deadline, and every measured process writes shared memory. ormad's and `LTTng`'s records
    /// come later than that, and handled out of order they break the chains.
    fn alarms_early(&self) -> bool {
        let uprobes = self.ormad == OrmadLink::Connected && self.ormad_sent.hot != Sel::None;
        self.clients.values().any(|c| c.chain_alarm)
            && self
                .active
                .iter()
                .flat_map(|r| r.options().chains.iter().flatten())
                .chain(&self.chains)
                .any(|c| c.deadline.is_some())
            && !uprobes
            && !self
                .shm
                .files
                .values()
                .any(|f| !f.preload() && self.lttng_takes(f.pid))
    }

    /// Between ticks: the alarms of the records written so far. False when they wait for the
    /// window.
    pub(super) fn early_alarms(&mut self) -> bool {
        if !self.alarms_early() {
            return false;
        }
        let now = sys::mono_ns();
        self.drain(now);
        self.ingest
            .settle(now.saturating_sub(SETTLE_NS), now, sys::real_ns());
        self.send_alarms();
        true
    }

    fn selected(&self, pid: u32) -> bool {
        self.selection.all || self.selection.pids.contains(&pid)
    }

    /// Brings the sources in line with clients, selection and recordings: `armed` per shared
    /// memory file, ormad's probes and streams, and the guard's list.
    fn refresh(&mut self) {
        let monitor = self.monitoring();
        let busy = monitor || !self.active.is_empty();
        if busy && self.unused {
            self.forget_window();
        }
        self.unused = !busy;
        // The LTTng files whose records monitoring or a recording takes, and whether monitoring
        // does.
        let lttng: BTreeMap<u32, bool> = self
            .shm
            .files
            .values()
            .filter(|f| !f.preload() && self.lttng_takes(f.pid))
            .map(|f| (f.pid, self.lttng_monitors(f.pid)))
            .collect();
        let Core {
            shm,
            active,
            method_by_pid,
            ..
        } = self;
        let (malloc, gpu, dds, rmw, loss) = (self.malloc, self.gpu, self.dds, self.rmw, self.loss);
        let selection = &self.selection;
        let want = |pid: u32, preload: bool| -> Option<u32> {
            let (mon, recs): (bool, Vec<&Active>) = if preload {
                let mon = monitor
                    && (selection.all || selection.pids.contains(&pid))
                    && method_by_pid
                        .get(&pid.to_string())
                        .is_none_or(|m| *m == Method::Preload);
                (
                    mon,
                    active.iter().filter(|r| r.wants_preload(pid)).collect(),
                )
            } else {
                let mon = *lttng.get(&pid)?;
                (mon, active.iter().filter(|r| r.wants_lttng(pid)).collect())
            };
            if !mon && recs.is_empty() {
                return None;
            }
            let on = |m: bool, asked: fn(&RecordOptions) -> Option<bool>| {
                (mon && m) || recs.iter().any(|r| asked(r.options()) == Some(true))
            };
            let mut options = 0;
            if preload && on(malloc, |o| o.malloc) {
                options |= ORMA_OPTION_MALLOC;
            }
            if on(gpu, |o| o.gpu) {
                options |= ORMA_OPTION_GPU;
            }
            if on(dds, |o| o.dds) {
                options |= ORMA_OPTION_DDS;
            }
            if on(rmw, |o| o.rmw) {
                options |= ORMA_OPTION_RMW;
            }
            if on(loss, |o| o.loss) {
                options |= ORMA_OPTION_LOSS;
            }
            Some(options)
        };
        let began = shm.arm(&want);
        self.ingest.add_broken(Sel::pids(began));

        let mut plan = Plan::default();
        if monitor || !self.active.is_empty() {
            plan.window_s = Some(self.window_s);
        }
        // Init events only, from every process: kept while a client is connected, so that a
        // recording it starts does not wait for them to come off and on again (1.1 s per probe).
        plan.discovery =
            !self.active.is_empty() || self.clients.values().any(|c| c.hello.is_some());
        if monitor {
            let uprobe: Vec<u32> = self
                .method_by_pid
                .iter()
                .filter(|(_, m)| **m == Method::Uprobe)
                .filter_map(|(p, _)| p.parse().ok())
                .filter(|p| self.selected(*p))
                .collect();
            plan.hot.add(Sel::pids(uprobe.iter().copied()));
            // LD_PRELOAD and LTTng processes time these calls themselves.
            if self.gpu {
                plan.gpu.add(Sel::pids(uprobe.iter().copied()));
            }
            if self.dds {
                plan.dds.add(Sel::pids(uprobe.iter().copied()));
            }
            if self.rmw {
                plan.rmw.add(Sel::pids(uprobe.iter().copied()));
            }
            if self.loss {
                plan.loss.add(Sel::pids(uprobe.iter().copied()));
            }
            // Rates, hops and losses come from individual publish and take records.
            plan.stream.add(Sel::pids(uprobe));
            if self.sched {
                plan.sched.add(selection_sel(&self.selection));
            }
            if self.futex {
                plan.futex.add(selection_sel(&self.selection));
            }
            if self.bandwidth {
                plan.bandwidth.add(selection_sel(&self.selection));
            }
        }
        // An ending recording keeps its probes and stream until ormad has flushed to it.
        for r in &self.active {
            let uprobe = r.uprobe_pids().map_or(Sel::All, Sel::pids);
            plan.hot.add(uprobe.clone());
            if r.options().gpu == Some(true) {
                plan.gpu.add(uprobe.clone());
            }
            if r.options().dds == Some(true) {
                plan.dds.add(uprobe.clone());
            }
            if r.options().rmw == Some(true) {
                plan.rmw.add(uprobe.clone());
            }
            if r.options().loss == Some(true) {
                plan.loss.add(uprobe.clone());
            }
            if r.kind() == RecordKind::Events {
                plan.stream.add(uprobe);
            }
            let t = r.targets();
            let targets = if record::every_process(t) {
                Sel::All
            } else {
                Sel::pids(t.pids.iter().copied())
            };
            if r.options().sched == Some(true) {
                plan.sched.add(targets.clone());
            }
            if r.options().futex == Some(true) {
                plan.futex.add(targets.clone());
            }
            if r.options().bandwidth == Some(true) {
                plan.bandwidth.add(targets);
            }
        }
        let unowned = self.ingest.unowned();
        plan.names = match &plan.hot {
            Sel::All => Sel::pids(unowned),
            Sel::Pids(p) => Sel::pids(unowned.intersection(p).copied()),
            Sel::None => Sel::None,
        };
        let mut known = plan.hot.clone();
        if plan.sched != Sel::None {
            let lttng: Vec<u32> = self
                .shm
                .files
                .values()
                .filter(|f| !f.preload() && self.lttng_takes(f.pid))
                .map(|f| f.pid)
                .collect();
            for f in self.shm.files.values_mut() {
                let taken = if f.preload() {
                    f.armed
                } else {
                    lttng.contains(&f.pid)
                };
                if taken && plan.sched.contains(f.pid) {
                    plan.user_words.extend(f.cur_cb_words());
                    known.add(Sel::pids([f.pid]));
                }
            }
        }
        // Off-CPU is known where ormad switches threads and knows their current callback: its
        // uprobe stack, or a shared memory file's words.
        let sched = match (self.ormad == OrmadLink::Connected, &plan.sched, known) {
            (false, _, _) => Sel::None,
            (true, Sel::All, k) => k,
            (true, s, Sel::All) => s.clone(),
            (true, Sel::Pids(a), Sel::Pids(b)) => Sel::pids(a.intersection(&b).copied()),
            _ => Sel::None,
        };
        self.ingest.set_sched(sched);
        let hot = self.hot(&plan.hot);
        self.ingest.set_hot(hot);
        let futex = match self.ormad {
            OrmadLink::Connected => plan.futex.clone(),
            _ => Sel::None,
        };
        self.ingest.set_probes(self.gpu_measured(), futex);
        let pss = self.pss || self.active.iter().any(|r| r.options().pss == Some(true));
        self.ingest.set_pss(pss);
        let loss = self.loss || self.active.iter().any(|r| r.options().loss == Some(true));
        self.ingest.set_loss(loss);
        self.ingest.add_broken(plan.loss.beyond(&self.loss_probes));
        self.loss_probes = plan.loss.clone();
        let (chains, latest) = self.flows();
        self.ingest.set_flows(chains, latest);
        self.send_plan(plan);
        self.lttng_refresh();
        self.update_guard();
    }

    fn gpu_measured(&self) -> bool {
        self.gpu || self.active.iter().any(|r| r.options().gpu == Some(true))
    }

    /// The chains and latest nodes of monitoring and of every recording: they share the window.
    fn flows(&self) -> (Vec<ChainSpec>, Vec<Regex>) {
        let mut chains = self.chains.clone();
        let mut latest = self.latest_nodes.clone();
        for o in self.active.iter().map(Active::options) {
            for c in o.chains.iter().flatten() {
                if !chains.contains(c) {
                    chains.push(c.clone());
                }
            }
            for n in o.latest_nodes.iter().flatten() {
                if !latest.contains(n) {
                    latest.push(n.clone());
                }
            }
        }
        let latest = chain::latest_nodes(&latest).expect("checked when configured");
        (chains, latest)
    }

    /// The processes whose hot events reach the model: ormad's `uprobe` ones while it is there,
    /// and the shared memory files that are armed or that the `LTTng` source takes.
    fn hot(&self, uprobe: &Sel) -> Sel {
        let mut hot = match self.ormad {
            OrmadLink::Connected => uprobe.clone(),
            _ => Sel::None,
        };
        hot.add(Sel::pids(
            self.shm
                .files
                .values()
                .filter(|f| {
                    if f.preload() {
                        f.armed
                    } else {
                        self.lttng_takes(f.pid)
                    }
                })
                .map(|f| f.pid),
        ));
        hot
    }

    fn send_plan(&mut self, plan: Plan) {
        if let Some(stream) = self.ormad_stream.as_mut() {
            for op in ormad::requests(&self.ormad_sent, &plan) {
                if ormad::send(stream, 0, op).is_err() {
                    let _ = stream.shutdown(Shutdown::Both);
                    break;
                }
            }
        }
        self.ormad_sent = plan;
    }

    fn update_guard(&mut self) {
        let list = Cleanup {
            lttng_home: self.config.lttng_home(),
            sessions: self.sessions.clone(),
            armed: self.shm.armed_paths(),
            recordings: self.active.iter().map(|r| r.dir.clone()).collect(),
        };
        if let Some(g) = self.guard.as_mut()
            && let Err(e) = g.update(&list)
        {
            eprintln!("orma-collectd: the guard is gone: {e}");
            self.guard = None;
        }
    }

    /// A new `LTTng` session name orma-collectd owns: the guard destroys it if orma-collectd dies,
    /// and `shutdown` destroys it. For the `LTTng` source (WP5).
    pub fn own_lttng_session(&mut self) -> String {
        let name = guard::session_name(self.next_session);
        self.next_session += 1;
        self.sessions.push(name.clone());
        self.update_guard();
        name
    }

    pub fn release_lttng_session(&mut self, name: &str) {
        self.sessions.retain(|s| s != name);
        self.update_guard();
    }

    fn write_active_list(&self) {
        let mut text = String::new();
        for r in &self.active {
            text.push_str(&r.dir.display().to_string());
            text.push('\n');
        }
        let path = self.config.active_list();
        let tmp = path.with_extension("tmp");
        let written = std::fs::create_dir_all(&self.config.data_dir)
            .and_then(|()| std::fs::write(&tmp, text))
            .and_then(|()| std::fs::rename(&tmp, &path));
        if let Err(e) = written {
            eprintln!("orma-collectd: {}: {e}", path.display());
        }
    }

    fn entity_of(pid: u32) -> String {
        record::entity(pid, sys::starttime(pid).unwrap_or(0))
    }

    fn drain(&mut self, now: u64) {
        let Core {
            shm,
            ingest,
            active,
            ..
        } = self;
        let changes = shm.drain(&mut |f: &ShmFile, batch: &[u8], _| {
            let entity = f.entity();
            let _ = deliver(
                ingest.as_mut(),
                active,
                Method::Preload,
                &mut |_| entity.clone(),
                batch,
                now,
            );
        });
        self.changes(changes);
    }

    fn scan(&mut self, now: u64) {
        let Core {
            shm,
            ingest,
            active,
            ..
        } = self;
        let changes = shm.scan(&mut |f: &ShmFile, batch: &[u8], _| {
            let entity = f.entity();
            let _ = deliver(
                ingest.as_mut(),
                active,
                Method::Preload,
                &mut |_| entity.clone(),
                batch,
                now,
            );
        });
        self.changes(changes);
    }

    fn changes(&mut self, changes: Vec<Change>) {
        if changes.is_empty() {
            return;
        }
        for change in changes {
            match change {
                Change::Opened { pid, starttime } => {
                    let id = record::entity(pid, starttime);
                    let text = format!("process {pid} writes orma shared memory");
                    self.event_line(Level::Info, "process_start", text, vec![id.clone()]);
                    let missing: Vec<(u16, &str)> = self
                        .shm
                        .files
                        .values()
                        .find(|f| f.pid == pid)
                        .map(|f| {
                            f.missing
                                .iter()
                                .map(|&e| (e, f.missing_reason(e)))
                                .collect()
                        })
                        .unwrap_or_default();
                    for (event, reason) in missing {
                        self.missing_line(event, reason, id.clone());
                    }
                }
                Change::Closed { pid, starttime } => {
                    let text = format!("process {pid} ended");
                    let ids = vec![record::entity(pid, starttime)];
                    self.event_line(Level::Info, "process_exit", text, ids);
                }
                Change::Corrupt {
                    pid,
                    starttime,
                    reason,
                } => {
                    let text = format!("shared memory of process {pid} is damaged: {reason}");
                    let ids = vec![record::entity(pid, starttime)];
                    self.event_line(Level::Error, "shm_corrupt", text, ids);
                }
                Change::Rejected { path, reason } => {
                    let text = format!("{}: {reason}", path.display());
                    self.event_line(Level::Warn, "shm_rejected", text, Vec::new());
                }
                Change::Held { pid, path } => {
                    let text = format!("process {pid}, {}: {HELD}", path.display());
                    self.event_line(Level::Warn, "shm_held", text, Vec::new());
                }
            }
        }
        self.refresh();
        self.broadcast_state();
    }

    /// A request whose answer `ormad_message` matches by the id returned; `None` without ormad.
    fn ormad_request(&mut self, op: OrmadOp) -> Option<u64> {
        let stream = self.ormad_stream.as_mut()?;
        let id = self.next_ormad_id;
        self.next_ormad_id += 1;
        ormad::send(stream, id, op).ok().map(|()| id)
    }

    /// Whether ormad has sent what it held for the ending recordings; asks it the first time.
    fn ormad_flushed(&mut self) -> bool {
        match self.ormad_flush {
            Flush::Done => true,
            Flush::Waiting { until_ns, .. } => sys::mono_ns() >= until_ns,
            Flush::Idle => {
                let uprobe = self
                    .active
                    .iter()
                    .any(|r| r.end.is_some() && r.methods().contains(&Method::Uprobe));
                let Some(id) = uprobe
                    .then(|| self.ormad_request(OrmadOp::Flush { drain_only: true }))
                    .flatten()
                else {
                    return true;
                };
                self.ormad_flush = Flush::Waiting {
                    id,
                    until_ns: sys::mono_ns() + FLUSH_WAIT_NS,
                };
                false
            }
        }
    }

    /// Finalizes the recordings whose `end` is set.
    fn finish_ended(&mut self) {
        if self.active.iter().all(|r| r.end.is_none()) || !self.ormad_flushed() {
            return;
        }
        self.ormad_flush = Flush::Idle;
        self.refresh();
        self.lttng_flush();
        let now = sys::mono_ns();
        self.drain(now);
        std::thread::sleep(DRAIN_AGAIN);
        self.drain(now);
        let (ended, kept): (Vec<Active>, Vec<Active>) = std::mem::take(&mut self.active)
            .into_iter()
            .partition(|r| r.end.is_some());
        self.active = kept;
        for r in ended {
            let (reason, detail) = r.end.clone().expect("partitioned");
            let summary = r.finalize(sys::mono_ns(), sys::real_ns());
            let ids = vec![summary.id.clone()];
            let detail = detail.map(|d| format!(": {d}")).unwrap_or_default();
            let text = format!("recording {} ended, {reason:?}{detail}", summary.id);
            if matches!(
                reason,
                EndReason::MaxDuration | EndReason::MaxSize | EndReason::DiskFloor
            ) {
                self.event_line(Level::Warn, "record_limit", text.clone(), ids.clone());
            }
            let level = match reason {
                EndReason::Error => Level::Error,
                _ => Level::Info,
            };
            self.event_line(level, "record_end", text, ids);
            self.finished.push_front(summary);
            self.finished.truncate(RECENT);
        }
        self.write_active_list();
        self.refresh();
        self.broadcast_state();
    }

    fn missing_line(&mut self, event: u16, reason: &str, id: String) {
        let name = catalog::info(event).map_or("unknown", |i| i.name);
        let text = format!("{name}: {reason}");
        self.event_line(Level::Warn, "probe_missing", text, vec![id]);
    }

    /// Leaves out of the coming window what came after the last one: the end of an earlier
    /// recording, of processes that may be gone.
    fn forget_window(&mut self) {
        let mut rows = std::mem::take(&mut self.shm.closed_rows);
        for f in self.shm.files.values_mut() {
            let mut lost = 0;
            f.tables(&mut rows, &mut |_, n| lost += n);
            if lost > 0 {
                self.shm.closed_drops.push((f.pid, f.entity(), lost));
            }
        }
        let now = sys::mono_ns();
        self.ingest.window(now, sys::real_ns(), 1, false);
        self.window_start = now;
    }

    fn window(&mut self, now: u64) {
        let t0 = sys::mono_ns();
        let window_ns = now - self.window_start;
        self.window_start = now;
        let real = sys::real_ns();
        let mut rows = std::mem::take(&mut self.shm.closed_rows);
        let mut lost = std::mem::take(&mut self.shm.closed_drops);
        let mut new_missing = Vec::new();
        for f in self.shm.files.values_mut() {
            let new = f.read_missing();
            new_missing.extend(
                new.into_iter()
                    .map(|e| (e, f.missing_reason(e), f.entity())),
            );
            let mut n = 0;
            f.tables(&mut rows, &mut |_, d| n += d);
            if n > 0 {
                lost.push((f.pid, f.entity(), n));
            }
        }
        if !rows.is_empty() {
            self.ingest.aggregates(Method::Preload, &rows);
        }
        let mut drops = 0;
        for (pid, entity, n) in lost {
            drops += n;
            self.ingest.add_broken(Sel::pids([pid]));
            for r in &mut self.active {
                if r.takes(pid, Method::Preload) {
                    r.add_lost(&entity, n, Method::Preload);
                }
            }
            let text = format!("process {pid} dropped {n} records: ring full");
            self.event_line(Level::Warn, "loss", text, vec![entity]);
        }
        for (event, reason, id) in new_missing {
            self.missing_line(event, reason, id);
        }
        let mut missing: Vec<ProbeMissing> = self
            .shm
            .files
            .values()
            .flat_map(|f| {
                f.missing.iter().map(|e| ProbeMissing {
                    pid: Some(f.pid),
                    method: Method::Preload,
                    point: catalog::info(*e).map_or("unknown", |i| i.name).into(),
                    reason: f.missing_reason(*e).into(),
                })
            })
            .collect();
        missing.extend(self.shm.held.iter().map(|(path, &pid)| ProbeMissing {
            pid: Some(pid),
            method: Method::Preload,
            point: "shm_reader".into(),
            reason: format!("{}: {HELD}", path.display()),
        }));

        self.ingest
            .set_lttng_span(std::mem::take(&mut self.lt.span_ns));
        let mut w = self.ingest.window(now, real, window_ns, true);
        self.send_alarms();
        self.early_lines(&w.chains);
        self.devices.fill(&mut w, sys::mono_ns());
        for f in self.shm.files.values().filter(|f| f.preload()) {
            let id = f.entity();
            if let Some(p) = w.processes.iter_mut().find(|p| p.id == id) {
                p.overflow = Some(f.overflow());
            }
        }
        self.window_seq += 1;
        w.seq = self.window_seq;
        w.replay = false;
        let cpu_ns = sys::cpu_ns();
        let (prev_cpu, prev_at) = self.cpu_prev;
        self.cpu_prev = (cpu_ns, now);
        w.agent.collectd.cpu_pct =
            Some((cpu_ns - prev_cpu) as f64 * 100.0 / (now - prev_at).max(1) as f64);
        w.agent.shm = ShmUse {
            files: self.shm.files.len() as u32,
            bytes: self.shm.bytes(),
            ring_drops: drops,
        };
        w.agent.probes_missing.extend(missing);
        let bandwidth = self.bandwidth
            || self
                .active
                .iter()
                .any(|r| r.options().bandwidth == Some(true));
        let methods: Vec<_> = w.processes.iter().map(|p| (p.pid, p.method)).collect();
        w.agent
            .probes_missing
            .extend(bandwidth_missing(bandwidth, &methods));
        self.lttng_window(&mut w);
        self.lttng_rotate();
        let rapl = match &self.ormad_window {
            None => Rapl::NoOrmad,
            Some(a) => a.rapl.as_deref().map_or(Rapl::Nothing, Rapl::Zones),
        };
        if let Some(host) = &mut w.host {
            host.power = Some(self.devices.power(&rapl));
        }
        if let Some(a) = &self.ormad_window {
            if let Some(host) = &mut w.host {
                host.memory_bus = a.memory_bus.as_ref().map(|b| self.devices.memory_bus(b));
            }
            w.agent.ormad = a.usage.clone();
            w.agent.bpf.clone_from(&a.bpf);
            w.agent.maps.clone_from(&a.maps);
            w.agent
                .probes_missing
                .extend(a.probes_missing.iter().cloned());
        }
        // Every point the window misses for a recording's processes, as the report reads them.
        for r in &mut self.active {
            let mine: Vec<ProbeMissing> = w
                .agent
                .probes_missing
                .iter()
                .filter(|m| m.pid.is_none_or(|p| r.takes(p, m.method)))
                .cloned()
                .collect();
            r.add_probes_missing(&mine);
        }
        w.behind = sys::mono_ns() - t0 >= window_ns;
        let running =
            |pid, start| procfs::stat(pid).is_some_and(|s| s.starttime() == start && !s.ended());
        // Before the window, so a client knows the lives of the processes it lists.
        if self.lives.update(&w, running) {
            self.broadcast_state();
        }

        let line = WindowLine {
            t_mono_ns: now,
            t_real_ns: real,
            snap: w,
        };
        if !self.active.is_empty() {
            let bytes = serde_json::to_vec(&line).expect("windows serialize");
            for r in &mut self.active {
                r.note_ros(&line.snap);
                r.append_window(&bytes);
            }
        }
        self.last_hists = line.snap.hists.clone().unwrap_or_default();
        let message = ServerMessage::Window(Box::new(line.snap));
        self.broadcast(&message, |c| c.window);
        let ServerMessage::Window(w) = message else {
            unreachable!()
        };
        self.last_window = Some(*w);
        if !self.active.is_empty() {
            self.broadcast_state();
        }
        self.follow_names();
    }

    /// The `host` stream: the machine's usage each window length while a client takes it.
    fn host_usage(&mut self, now: u64) {
        if !self.clients.values().any(|c| c.hello.is_some() && c.host) {
            self.usage.stop();
            return;
        }
        if !self.usage.started() {
            self.usage.start(now);
            self.usage_at = now;
            return;
        }
        if now - self.usage_at < (self.window_s * 1e9) as u64 {
            return;
        }
        let message = ServerMessage::Host(HostUsage {
            t_real_ns: sys::real_ns(),
            window_ns: now - self.usage_at,
            usage: self.usage.sample(now),
        });
        self.usage_at = now;
        self.broadcast(&message, |c| c.host);
    }

    fn known(&self) -> Known {
        self.last_window.as_ref().map(Known::of).unwrap_or_default()
    }

    /// The method monitoring takes `pid` by when the selection lists it without one: as
    /// `record_start`'s `auto` settles.
    fn monitor_method(&self, pid: u32) -> Option<Method> {
        if self.shm.has_pid(pid) {
            Some(Method::Preload)
        } else if self.lt.on() && self.lt.apps.contains(&pid) {
            Some(Method::Lttng)
        } else if self.ormad == OrmadLink::Connected {
            Some(Method::Uprobe)
        } else {
            None
        }
    }

    /// A pid the client gave no method takes `auto`'s. A process seen before its first ROS
    /// event has no preload file yet and settles on uprobe: once the file appears it moves to
    /// preload, which then measures it instead of the probes.
    fn settle_selection(&mut self) -> bool {
        // Whether a pid took or changed its method.
        let mut moved = false;
        for pid in self.selection.pids.clone() {
            let Some(m) = self.monitor_method(pid) else {
                continue;
            };
            let key = pid.to_string();
            match self.method_by_pid.get(&key) {
                None => {
                    self.method_by_pid.insert(key, m);
                    self.settled.insert(pid);
                    moved = true;
                }
                Some(Method::Uprobe) if m == Method::Preload && self.settled.contains(&pid) => {
                    self.method_by_pid.insert(key, m);
                    moved = true;
                }
                Some(_) => {}
            }
        }
        moved
    }

    /// Matches the name targets of the selection and of the recordings against the last window:
    /// a node or topic that appears takes its processes in.
    fn follow_names(&mut self) {
        let known = self.known();
        let mut changed = false;
        if let Some((names, listed)) = &self.names {
            let mut pids = names.pids(&known);
            pids.extend(listed);
            let pids: Vec<u32> = pids.into_iter().collect();
            if pids != self.selection.pids {
                self.selection.pids = pids;
                changed = true;
            }
        }
        changed |= self.settle_selection();
        let Core {
            active, shm, lt, ..
        } = self;
        let ormad = self.ormad == OrmadLink::Connected;
        let apps = &lt.apps;
        let registered = |pid: u32| apps.contains(&pid);
        let lttng = lt.on().then_some(&registered as &dyn Fn(u32) -> bool);
        for r in active.iter_mut() {
            if let Some(names) = r.names.clone() {
                changed |= r.add_pids(&names.pids(&known), ormad, &|p| shm.has_pid(p), lttng);
            }
        }
        if changed {
            self.refresh();
            self.broadcast_state();
        }
    }

    /// Whether ormad's windows end orma-collectd's: two clocks of one period would now and then
    /// put two of ormad's windows into one of orma-collectd's.
    fn ormad_clock(&self) -> bool {
        self.ormad == OrmadLink::Connected && self.ormad_sent.window_s.is_some()
    }

    /// One step of the main loop; `Some` when orma-collectd should end.
    /// `Exit::Signal` once a stop has ended every recording.
    pub(super) fn tick(&mut self, stop: bool) -> Option<Exit> {
        if stop {
            for r in self.active.iter_mut().filter(|r| r.end.is_none()) {
                r.end = Some((
                    EndReason::CollectorExit,
                    Some("orma-collectd ended by SIGTERM or SIGINT".into()),
                ));
            }
            self.finish_ended();
            if self.active.is_empty() {
                return Some(Exit::Signal);
            }
        }
        let now = sys::mono_ns();
        if now - self.scanned_at >= SCAN_EVERY_NS {
            self.scanned_at = now;
            self.scan(now);
            self.refresh();
        }
        if self.realtime.stepped() {
            for r in &mut self.active {
                r.meta.realtime_steps.push(now);
            }
            let text = "CLOCK_REALTIME stepped: header.stamp ages and source_timestamp checks \
                        of this window compare against the wrong wall time"
                .into();
            self.event_line(Level::Warn, "realtime_step", text, Vec::new());
        }
        self.drain(now);
        self.lttng_poll();
        let disk = self.config.disk;
        for r in &mut self.active {
            r.check(now, disk);
        }
        self.finish_ended();
        let busy = self.monitoring() || !self.active.is_empty();
        if busy {
            self.devices.start(sys::mono_ns());
        } else {
            self.devices.stop();
        }
        self.host_usage(now);
        if !busy {
            self.window_start = now;
        } else if !self.ormad_clock() && now - self.window_start >= (self.window_s * 1e9) as u64 {
            self.window(now);
        }
        if self.clients.is_empty() && self.active.is_empty() {
            let since = *self.idle_since.get_or_insert(now);
            if now - since >= self.config.idle.as_nanos() as u64 {
                return Some(Exit::Idle);
            }
        } else {
            self.idle_since = None;
        }
        None
    }

    /// Ends what orma-collectd owns, so the guard has nothing left to do.
    pub(super) fn shutdown(&mut self) {
        self.lttng_close();
        let _ = self.shm.arm(&|_, _| None);
        if let Some(s) = self.ormad_stream.take() {
            let _ = s.shutdown(Shutdown::Both);
        }
        let home = self.config.lttng_home();
        for name in std::mem::take(&mut self.sessions) {
            if let Err(e) = guard::destroy_session(&home, &name) {
                eprintln!("orma-collectd: {e}");
            }
        }
        if let Some(g) = self.guard.take()
            && let Err(e) = g.close()
        {
            eprintln!("orma-collectd: closing the guard: {e}");
        }
        for (_, c) in std::mem::take(&mut self.clients) {
            let _ = c.stream.shutdown(Shutdown::Both);
        }
    }

    pub(super) fn replay_add(&mut self, client: u64, request: u64, replay: Replay) {
        let Some(c) = self.clients.get_mut(&client) else {
            return;
        };
        let replay_id = format!("rp-{}", self.next_replay);
        self.next_replay += 1;
        c.replays.insert(replay_id.clone(), replay);
        self.send(
            client,
            &reply(
                request,
                ReplyBody::ReplayOpened {
                    replay_id: replay_id.clone(),
                },
            ),
        );
        if let Some(r) = self
            .clients
            .get(&client)
            .and_then(|c| c.replays.get(&replay_id))
        {
            r.play(1.0).expect("rate 1 is valid");
        }
    }

    fn replay(
        &mut self,
        client: u64,
        id: u64,
        replay_id: &str,
        act: impl FnOnce(&Replay) -> Result<(), String>,
    ) -> ServerMessage {
        match self
            .clients
            .get(&client)
            .and_then(|c| c.replays.get(replay_id))
        {
            Some(r) => match act(r) {
                Ok(()) => ok(id),
                Err(e) => bad(id, e),
            },
            None => bad(id, format!("no replay {replay_id} on this connection")),
        }
    }

    fn select(&mut self, id: u64, select: Select) -> ServerMessage {
        if let Some(k) = select
            .method_by_pid
            .keys()
            .find(|k| k.parse::<u32>().is_err())
        {
            return bad(id, format!("method_by_pid key {k:?} is not a pid"));
        }
        if !self.lt.on() && select.method_by_pid.values().any(|m| *m == Method::Lttng) {
            return bad(
                id,
                "method lttng needs lttng, lttng-sessiond, babeltrace and setpriv on PATH",
            );
        }
        let s = &select.selection;
        let names = match Names::new(s.node.as_ref(), s.topic.as_ref(), s.exclude.as_ref()) {
            Err(e) => return bad(id, e),
            Ok(Some(_)) if s.all => return bad(id, "all with node, topic or exclude"),
            Ok(names) => names,
        };
        let mut selection = select.selection;
        // All, or all but the excluded, takes every live process in by name, so each settles a
        // method and the uprobe ones get probes (design 6.1).
        let every = names.as_ref().map_or(selection.all, |n| {
            n.only_excludes() && selection.pids.is_empty()
        });
        let names = if every {
            names.or(Some(Names::every()))
        } else {
            names
        };
        selection.all |= every;
        self.names = names.map(|n| {
            let listed = selection.pids.clone();
            let mut pids = n.pids(&self.known());
            pids.extend(&listed);
            selection.pids = pids.into_iter().collect();
            (n, listed)
        });
        self.selection = selection;
        // A listed pid without a method settles as record_start's auto does.
        self.method_by_pid = select.method_by_pid;
        self.settled.clear();
        self.settle_selection();
        self.refresh();
        self.broadcast_state();
        if self.selection.all {
            let text = "all processes: uprobe on those not started with `orma run`";
            self.event_line(Level::Info, "select_all", text.into(), Vec::new());
        }
        ok(id)
    }

    fn record_start(&mut self, client: u64, id: u64, mut options: RecordOptions) -> ServerMessage {
        let known = self.known();
        let ongoing = self.active.len();
        if ongoing >= record::MAX_ACTIVE {
            return bad(
                id,
                format!("{ongoing} recordings in progress, the most there can be"),
            );
        }
        let hello = self.clients[&client].hello.clone().expect("after hello");
        let real = sys::real_ns();
        let shm = &self.shm;
        let apps = &self.lt.apps;
        let registered = |pid: u32| apps.contains(&pid);
        let records_dir = self.config.records_dir();
        let cx = Context {
            id: format!("r-{}-{}", record::utc_stamp(real), self.next_record),
            records_dir: &records_dir,
            caps: &self.config.caps,
            disk: self.config.disk,
            owner: Owner {
                uid: self.uid,
                client: hello.client,
                pid: hello.pid,
                host: self.host.hostname.clone(),
            },
            host: self.host.clone(),
            ormad: self.ormad == OrmadLink::Connected,
            preload: &|pid| shm.has_pid(pid),
            lttng: self.lt.on().then_some(&registered as &dyn Fn(u32) -> bool),
            mono_ns: sys::mono_ns(),
            real_ns: real,
        };
        let names = match options
            .targets
            .as_ref()
            .map(|t| Names::new(t.node.as_ref(), t.topic.as_ref(), t.exclude.as_ref()))
        {
            Some(Err(e)) => return bad(id, e),
            Some(Ok(Some(_))) if options.targets.as_ref().is_some_and(|t| t.all) => {
                return bad(id, "all with node, topic or exclude");
            }
            Some(Ok(names)) => names,
            None => None,
        };
        if let (Some(n), Some(t)) = (&names, options.targets.as_mut()) {
            let mut pids = n.pids(&known);
            pids.extend(&t.pids);
            t.pids = pids.into_iter().collect();
        }
        let mut active = match record::start(options, cx) {
            Ok(a) => a,
            Err(e) => return bad(id, e),
        };
        active.names = names;
        self.next_record += 1;
        let (record_id, dir) = (active.id.clone(), active.dir.display().to_string());
        // Entities made before the recording are named by the init records the files kept.
        let now = sys::mono_ns();
        for f in self.shm.files.values().filter(|f| f.init_n > 0) {
            if active.wants_preload(f.pid) && active.takes(f.pid, Method::Preload) {
                active.append_events(&f.entity(), &f.init, f.init_n, now);
            }
        }
        self.active.push(active);
        self.write_active_list();
        self.refresh();
        let text = format!("recording {record_id} started in {dir}");
        self.event_line(Level::Info, "record_start", text, vec![record_id.clone()]);
        self.broadcast_state();
        reply(id, ReplyBody::RecordStarted { record_id, dir })
    }

    fn record_dir(&mut self, record_id: &str) -> Option<PathBuf> {
        if let Some(r) = self.active.iter_mut().find(|r| r.id == record_id) {
            let _ = r.write_meta();
            return Some(r.dir.clone());
        }
        self.finished
            .iter()
            .find(|r| r.id == record_id)
            .map(|r| PathBuf::from(&r.dir))
    }

    fn detail(&self, id: u64, entity: String, what: DetailWhat) -> ServerMessage {
        let Some(w) = &self.last_window else {
            return bad(id, "no window yet");
        };
        let mut detail = Detail {
            entity: entity.clone(),
            what,
            hists: None,
            flows: None,
            threads: None,
        };
        match what {
            DetailWhat::Hist => {
                detail.hists = Some(self.last_hists.get(&entity).cloned().unwrap_or_default());
            }
            DetailWhat::Flows => {
                let mine = |f: &&Flow| [&f.id, &f.node, &f.input, &f.output].contains(&&entity);
                detail.flows = Some(w.flows.iter().filter(mine).cloned().collect());
            }
            DetailWhat::Threads => {
                let prefix = entity.strip_prefix("p:").map(|p| format!("t:{p}:"));
                let mine = |t: &&Thread| {
                    t.id == entity
                        || prefix.as_ref().is_some_and(|p| t.id.starts_with(p))
                        || t.bucket.split_once(':').is_some_and(|(_, e)| e == entity)
                };
                detail.threads = Some(w.threads.iter().filter(mine).cloned().collect());
            }
        }
        reply(id, ReplyBody::Detail(detail))
    }

    /// Asks ormad for its items over the selection; the reply waits for its answer.
    /// Without ormad, collectd's own items at once.
    fn selfcheck(&mut self, client: u64, id: u64, duration_s: f64) -> Option<ServerMessage> {
        let pids = if self.selection.all {
            Vec::new()
        } else {
            self.selection.pids.clone()
        };
        if let Some(ormad_id) = self.ormad_request(OrmadOp::Selfcheck { duration_s, pids }) {
            self.ormad_selfchecks.push(Selfcheck {
                ormad_id,
                client,
                id,
            });
            return None;
        }
        let link = format!("{:?}", self.ormad).to_lowercase();
        Some(self.selfcheck_reply(id, CheckStatus::Unknown, link, Vec::new()))
    }

    /// The pending `selfcheck` ormad's message `ormad_id` answers, answered with its checks.
    fn selfcheck_answered(
        &mut self,
        ormad_id: u64,
        status: CheckStatus,
        detail: String,
        from: Vec<Check>,
    ) -> bool {
        let Some(i) = self
            .ormad_selfchecks
            .iter()
            .position(|s| s.ormad_id == ormad_id)
        else {
            return false;
        };
        let s = self.ormad_selfchecks.remove(i);
        let answer = self.selfcheck_reply(s.id, status, detail, from);
        self.send(s.client, &answer);
        true
    }

    fn selfcheck_reply(
        &self,
        id: u64,
        ormad: CheckStatus,
        detail: String,
        from_ormad: Vec<Check>,
    ) -> ServerMessage {
        let mut checks = vec![
            Check {
                item: "ormad".into(),
                status: ormad,
                detail,
            },
            Check {
                item: "lttng".into(),
                status: match self.lttng {
                    LttngState::Available => CheckStatus::Pass,
                    LttngState::Absent => CheckStatus::Unknown,
                },
                detail: "lttng on PATH".into(),
            },
        ];
        for f in self.shm.files.values() {
            // Fail only for a point that exists and could not be hooked (design 20.16.10).
            let names = |absent: bool| -> Vec<&str> {
                f.missing
                    .iter()
                    .filter(|e| f.absent.contains(e) == absent)
                    .map(|e| catalog::info(*e).map_or("unknown", |i| i.name))
                    .collect()
            };
            let (failed, absent) = (names(false), names(true));
            let mut detail = Vec::new();
            if !failed.is_empty() {
                detail.push(format!("no original function: {}", failed.join(", ")));
            }
            if !absent.is_empty() {
                detail.push(format!("not in the loaded library: {}", absent.join(", ")));
            }
            checks.push(Check {
                item: format!("intercept {}", f.entity()),
                status: match (failed.is_empty(), absent.is_empty()) {
                    (false, _) => CheckStatus::Fail,
                    (true, false) => CheckStatus::Unknown,
                    (true, true) => CheckStatus::Pass,
                },
                detail: if detail.is_empty() {
                    "every intercept point found its original function".into()
                } else {
                    detail.join("; ")
                },
            });
        }
        for f in self.shm.files.values().filter(|f| f.preload()) {
            let (found, mapped, live) = f.host_ids();
            if found && f.ns_pid == f.pid && procfs::ns_pid(f.pid).is_none() {
                continue;
            }
            checks.push(Check {
                item: format!("container pid {} (preload)", f.pid),
                status: match (found, mapped == live, live) {
                    (false, _, _) | (_, false, _) => CheckStatus::Fail,
                    (_, _, 0) => CheckStatus::Unknown,
                    _ => CheckStatus::Pass,
                },
                detail: format!(
                    "file pid {} is host pid {} ({}); {mapped} of {live} live slot tids are host \
                     threads of it",
                    f.ns_pid,
                    f.pid,
                    if found {
                        "same starttime"
                    } else {
                        "no such process with its starttime"
                    }
                ),
            });
        }
        checks.extend(from_ormad);
        reply(id, ReplyBody::Selfcheck { checks })
    }

    /// Answers one request from client `client`; false closes the connection.
    pub(super) fn handle(&mut self, client: u64, request: ClientRequest) -> bool {
        let id = request.id;
        let hello = self.said_hello(client);
        let answer = match request.op {
            ClientOp::Hello(h) => {
                if let Err(e) = check_proto(id, h.proto) {
                    self.send(client, &ServerMessage::Error(e));
                    return false;
                }
                if let Some(c) = self.clients.get_mut(&client) {
                    c.hello = Some(h);
                }
                let server = ServerHello {
                    proto: PROTO,
                    server: "orma-collectd".into(),
                    version: env!("ORMA_VERSION").into(),
                };
                self.send(client, &ServerMessage::Hello(server));
                let state = ServerMessage::State(self.state());
                self.send(client, &state);
                self.refresh();
                return true;
            }
            _ if !hello => bad(id, "hello first"),
            ClientOp::Subscribe { streams } => {
                if let Some(c) = self.clients.get_mut(&client) {
                    c.window = streams.contains(&Stream::Window);
                    c.event_line = streams.contains(&Stream::EventLine);
                    c.host = streams.contains(&Stream::Host);
                    c.chain_alarm = streams.contains(&Stream::ChainAlarm);
                }
                // A first window watcher arms the sources now rather than at the next scan.
                self.refresh();
                ok(id)
            }
            ClientOp::Select(select) => self.select(id, select),
            ClientOp::Configure(c) => {
                let flows = chain::check(c.chains.as_deref().unwrap_or_default()).and_then(|()| {
                    chain::latest_nodes(c.latest_nodes.as_deref().unwrap_or_default())
                });
                if let Some(w) = c
                    .window_s
                    .filter(|w| !(*w > 0.0 && Duration::try_from_secs_f64(*w).is_ok()))
                {
                    bad(
                        id,
                        format!("window_s {w} is not a positive number of seconds"),
                    )
                } else if let Err(e) = flows {
                    bad(id, e)
                } else {
                    self.window_s = c.window_s.unwrap_or(self.window_s);
                    self.bandwidth = c.bandwidth.unwrap_or(self.bandwidth);
                    self.sched = c.sched.unwrap_or(self.sched);
                    self.malloc = c.malloc.unwrap_or(self.malloc);
                    self.pss = c.pss.unwrap_or(self.pss);
                    self.gpu = c.gpu.unwrap_or(self.gpu);
                    self.dds = c.dds.unwrap_or(self.dds);
                    self.rmw = c.rmw.unwrap_or(self.rmw);
                    self.loss = c.loss.unwrap_or(self.loss);
                    self.futex = c.futex.unwrap_or(self.futex);
                    self.chains = c.chains.unwrap_or(std::mem::take(&mut self.chains));
                    self.latest_nodes = c
                        .latest_nodes
                        .unwrap_or(std::mem::take(&mut self.latest_nodes));
                    if let Some(hz) = c.expected_hz {
                        self.ingest.set_expected_hz(hz);
                    }
                    self.refresh();
                    self.broadcast_state();
                    ok(id)
                }
            }
            ClientOp::RecordStart(options) => self.record_start(client, id, options),
            ClientOp::RecordStop { record_id } => {
                match self.active.iter_mut().find(|r| r.id == record_id) {
                    Some(r) => {
                        r.end = Some((EndReason::UserStop, None));
                        self.finish_ended();
                        ok(id)
                    }
                    None => bad(id, format!("no recording {record_id} in progress")),
                }
            }
            ClientOp::RecordList => {
                let now = sys::mono_ns();
                let mut recordings: Vec<Recording> =
                    self.active.iter().map(|r| r.summary(now)).collect();
                recordings.extend(self.finished.iter().cloned());
                reply(id, ReplyBody::Recordings { recordings })
            }
            ClientOp::RecordShow { record_id, dir } => {
                let dir = match (record_id, dir) {
                    (_, Some(dir)) => Some(PathBuf::from(dir)),
                    (Some(r), None) => self.record_dir(&r),
                    (None, None) => None,
                };
                let read = |d: PathBuf| {
                    let meta = show::recover(&d).map_err(|e| format!("{}: {e}", d.display()))?;
                    Ok::<_, String>((meta, show::event_lines(&d)))
                };
                match dir.map(read) {
                    Some(Ok((meta, lines))) => reply(
                        id,
                        ReplyBody::RecordShow {
                            table: VerifyTable {
                                event_lines: lines,
                                ..show::table(&meta, sys::mono_ns())
                            },
                        },
                    ),
                    Some(Err(e)) => bad(id, e),
                    None => bad(id, "record_show needs a known record_id or a dir"),
                }
            }
            ClientOp::Detail { entity, what } => self.detail(id, entity, what),
            ClientOp::ReplaySeek { replay_id, frame } => {
                self.replay(client, id, &replay_id, |r| r.seek(frame))
            }
            ClientOp::ReplayPlay { replay_id, rate } => {
                self.replay(client, id, &replay_id, |r| r.play(rate))
            }
            ClientOp::ReplayPause { replay_id } => self.replay(client, id, &replay_id, |r| {
                r.pause();
                Ok(())
            }),
            ClientOp::ReplayClose { replay_id } => {
                match self
                    .clients
                    .get_mut(&client)
                    .and_then(|c| c.replays.remove(&replay_id))
                {
                    Some(_) => ok(id),
                    None => bad(id, format!("no replay {replay_id} on this connection")),
                }
            }
            ClientOp::Selfcheck { duration_s } => match self.selfcheck(client, id, duration_s) {
                Some(answer) => answer,
                None => return true,
            },
            ClientOp::Export { .. } | ClientOp::ReplayOpen { .. } | ClientOp::Bye => {
                unreachable!("the connection's thread answers these")
            }
        };
        self.send(client, &answer);
        true
    }
}

/// ormad's link, from its reader thread.
impl Core {
    pub(crate) fn ormad_up(&mut self, stream: UnixStream) {
        let now = sys::mono_ns();
        self.ormad_stream = Some(stream);
        self.ormad_sent = Plan::default();
        let back = self.ormad == OrmadLink::Lost;
        self.ormad = OrmadLink::Connected;
        for r in &mut self.active {
            r.gap_close(now);
        }
        if back {
            self.event_line(
                Level::Info,
                "ormad_back",
                "ormad is back".into(),
                Vec::new(),
            );
        }
        self.refresh();
        self.broadcast_state();
    }

    /// `Absent`, `Denied` or `Lost`.
    pub(crate) fn ormad_down(&mut self, link: OrmadLink) {
        let link = match (self.ormad, link) {
            (OrmadLink::Lost, OrmadLink::Absent) => OrmadLink::Lost,
            (_, l) => l,
        };
        self.ormad_stream = None;
        self.ormad_window = None;
        if let Flush::Waiting { .. } = self.ormad_flush {
            self.ormad_flush = Flush::Done;
        }
        for ormad_id in self
            .ormad_selfchecks
            .iter()
            .map(|s| s.ormad_id)
            .collect::<Vec<_>>()
        {
            let detail = "ormad went away before it answered".to_string();
            self.selfcheck_answered(ormad_id, CheckStatus::Unknown, detail, Vec::new());
        }
        if link == self.ormad {
            return;
        }
        if self.ormad == OrmadLink::Connected {
            let now = sys::mono_ns();
            for r in &mut self.active {
                r.gap_open("ormad", "ormad_lost", now);
            }
            let text = "lost ormad: uprobe and kernel events stop until it is back".into();
            self.event_line(Level::Warn, "ormad_lost", text, Vec::new());
        }
        self.ormad = link;
        self.ingest.set_sched(Sel::None);
        self.ingest.set_probes(self.gpu_measured(), Sel::None);
        let hot = self.hot(&Sel::None);
        self.ingest.set_hot(hot);
        self.broadcast_state();
    }

    pub(crate) fn ormad_message(&mut self, message: OrmadMessage) {
        match message {
            OrmadMessage::Window(w) => {
                self.ingest.aggregates(Method::Uprobe, &w.aggregates);
                // The other kinds lose aggregate rows or attribution, not records. A program run
                // the kernel skipped as recursive may have been a record.
                let lost = w.lost["ring"] + w.lost.get("recursion").copied().unwrap_or(0);
                if lost > 0 {
                    self.ingest.add_broken(Sel::All);
                }
                for r in &mut self.active {
                    if r.methods().contains(&Method::Uprobe) {
                        if lost > 0 {
                            r.add_lost("ormad", lost, Method::Uprobe);
                        }
                        let since = r.meta.started.mono_ns;
                        let changes = w.probe_changes.iter().filter(|c| c.to_ns >= since);
                        r.meta.probe_changes.extend(changes.cloned());
                    }
                }
                self.ormad_window = Some(w);
                if self.monitoring() || !self.active.is_empty() {
                    self.window(sys::mono_ns());
                }
            }
            OrmadMessage::EventLine(line) => self.send_line(line),
            OrmadMessage::Error(e) => {
                let text = format!("ormad: {}: {}", e.code, e.message);
                let answered = e.id.is_some_and(|id| {
                    self.selfcheck_answered(id, CheckStatus::Unknown, text.clone(), Vec::new())
                });
                if !answered {
                    self.event_line(Level::Warn, "ormad_error", text, Vec::new());
                }
            }
            OrmadMessage::Reply(r) => {
                if matches!(self.ormad_flush, Flush::Waiting { id, .. } if id == r.id) {
                    self.ormad_flush = Flush::Done;
                    self.finish_ended();
                } else if let ReplyBody::Selfcheck { checks } = r.body {
                    let connected = "connected".to_string();
                    self.selfcheck_answered(r.id, CheckStatus::Pass, connected, checks);
                }
            }
            OrmadMessage::Hello(_) => {}
        }
    }

    pub(crate) fn ormad_events(&mut self, batch: &[u8]) {
        let now = sys::mono_ns();
        let Core { ingest, active, .. } = self;
        let mut starttimes = BTreeMap::new();
        let delivered = deliver(
            ingest.as_mut(),
            active,
            Method::Uprobe,
            &mut |pid| {
                starttimes
                    .entry(pid)
                    .or_insert_with(|| Core::entity_of(pid))
                    .clone()
            },
            batch,
            now,
        );
        if let Err(e) = delivered {
            let text = format!("ormad sent a bad event batch: {e}");
            self.event_line(Level::Error, "ormad_error", text, Vec::new());
        }
    }
}

/// Why a held shared memory file leaves its process's values empty (design 20.17.4).
const HELD: &str = "another orma-collectd of this user reads this file: while it does, this one \
                    gets none of the process's records";

/// `--bandwidth` reads the serialized size with uprobes only (design 13.7): a process recorded
/// another way has no `bw_bps`, and the window says why.
fn bandwidth_missing(on: bool, processes: &[(u32, Option<Method>)]) -> Vec<ProbeMissing> {
    if !on {
        return Vec::new();
    }
    processes
        .iter()
        .filter_map(|&(pid, method)| {
            let method = method.filter(|m| *m != Method::Uprobe)?;
            Some(ProbeMissing {
                pid: Some(pid),
                method,
                point: "dds_serialized_size".into(),
                reason: "--bandwidth reads the serialized size with uprobes; this process is not \
                         recorded by uprobes, so its bw_bps is not measured"
                    .into(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bandwidth_of_a_process_not_on_uprobes_is_missing_with_a_reason() {
        let procs = [
            (1, Some(Method::Uprobe)),
            (2, Some(Method::Preload)),
            (3, Some(Method::Lttng)),
            (4, None),
        ];
        assert!(bandwidth_missing(false, &procs).is_empty());
        let missing = bandwidth_missing(true, &procs);
        let pids: Vec<_> = missing.iter().map(|m| m.pid).collect();
        assert_eq!(pids, [Some(2), Some(3)]);
        assert!(missing.iter().all(|m| m.point == "dds_serialized_size"));
    }
}
