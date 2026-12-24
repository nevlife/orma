//! The ormad source against a fake ormad: hello, the requests that follow the
//! selection and recordings, event batches into recordings, windows into the model, a lost
//! ormad leaving a gap, `selfcheck` replies that carry ormad's checks, and the current callbacks
//! of `liborma_lttng.so`'s file handed to ormad.

mod collectd;

use std::collections::BTreeMap;
use std::mem::offset_of;
use std::os::unix::fs::FileExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use collectd::*;
use orma_collectd::sources::ormad::{Plan, Sel, requests};
use orma_common::events::*;
use orma_common::shm::{ORMA_BACKEND_LTTNG, ORMA_BACKEND_SHM, ORMA_OPTION_GPU, orma_shm_header};
use orma_proto::fake::shm::{FakeShm, Geometry};
use orma_proto::frame::{self, Kind};
use orma_proto::msg::*;
use orma_proto::records;

#[derive(Clone, Default)]
struct FakeOrmad {
    received: Arc<Mutex<Vec<OrmadOp>>>,
    conn: Arc<Mutex<Option<UnixStream>>>,
    connections: Arc<Mutex<u32>>,
    /// Whether a selfcheck gets its answer; without, it waits until the connection drops.
    answers_selfcheck: Arc<AtomicBool>,
    /// Bumped by each `window` request; the ticker of an older one stops.
    ticker: Arc<AtomicU64>,
    /// A period of its own in ms, instead of the requested `window_s`; 0 for none.
    period_ms: Arc<AtomicU64>,
}

fn empty_ormad_window(seq: u64) -> OrmadMessage {
    OrmadMessage::Window(OrmadWindow {
        seq,
        t_mono_ns: 0,
        window_ns: 0,
        aggregates: Vec::new(),
        bpf: Vec::new(),
        maps: Vec::new(),
        lost: [("ring".to_string(), 0)].into(),
        probes_missing: Vec::new(),
        usage: None,
        probe_changes: Vec::new(),
        memory_bus: None,
        rapl: None,
    })
}

const ORMAD_CHECK: &str = "tracepoint layout";

impl FakeOrmad {
    fn start(path: &Path) -> FakeOrmad {
        FakeOrmad::default().listen(path)
    }

    fn listen(self, path: &Path) -> FakeOrmad {
        let fake = self;
        let listener = UnixListener::bind(path).unwrap();
        let f = fake.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let hello = frame::read(&mut stream).unwrap().unwrap();
                let hello: OrmadRequest = serde_json::from_slice(&hello.payload).unwrap();
                assert!(matches!(hello.op, OrmadOp::Hello(_)));
                let reply = OrmadMessage::Hello(ServerHello {
                    proto: PROTO,
                    server: "ormad".into(),
                    version: "0".into(),
                });
                // Counted before the reply, which is what lets orma-collectd report connected.
                *f.conn.lock().unwrap() = Some(stream.try_clone().unwrap());
                *f.connections.lock().unwrap() += 1;
                frame::write_json(&mut stream, &reply).unwrap();
                while let Ok(Some(m)) = frame::read(&mut stream) {
                    let r: OrmadRequest = serde_json::from_slice(&m.payload).unwrap();
                    let body = match &r.op {
                        OrmadOp::Flush { .. } => Some(ReplyBody::Empty {}),
                        OrmadOp::Selfcheck { .. }
                            if f.answers_selfcheck.load(Ordering::Relaxed) =>
                        {
                            Some(ReplyBody::Selfcheck {
                                checks: vec![Check {
                                    item: ORMAD_CHECK.into(),
                                    status: CheckStatus::Pass,
                                    detail: "at the built offsets".into(),
                                }],
                            })
                        }
                        _ => None,
                    };
                    if let Some(body) = body {
                        let reply = OrmadMessage::Reply(Reply {
                            id: r.id,
                            ok: true,
                            body,
                        });
                        f.try_send(&reply);
                    }
                    if let OrmadOp::Window { window_s } = r.op {
                        let own = f.period_ms.load(Ordering::Relaxed);
                        f.tick(match own {
                            0 => Duration::from_secs_f64(window_s),
                            ms => Duration::from_millis(ms),
                        });
                    }
                    f.received.lock().unwrap().push(r.op);
                }
            }
        });
        fake
    }

    /// Sends a window every `every`, as ormad does after a `window` request.
    fn tick(&self, every: Duration) {
        let generation = self.ticker.fetch_add(1, Ordering::Relaxed) + 1;
        let f = self.clone();
        thread::spawn(move || {
            for seq in 1.. {
                thread::sleep(every);
                if f.ticker.load(Ordering::Relaxed) != generation
                    || !f.try_send(&empty_ormad_window(seq))
                {
                    break;
                }
            }
        });
    }

    fn try_send(&self, m: &OrmadMessage) -> bool {
        let mut conn = self.conn.lock().unwrap();
        conn.as_mut()
            .is_some_and(|s| frame::write_json(s, m).is_ok())
    }

    fn ops(&self) -> Vec<OrmadOp> {
        self.received.lock().unwrap().clone()
    }

    fn has(&self, want: impl Fn(&OrmadOp) -> bool) -> bool {
        self.ops().iter().any(want)
    }

    fn send(&self, kind: Kind, payload: &[u8]) {
        let mut conn = self.conn.lock().unwrap();
        frame::write(conn.as_mut().unwrap(), kind, payload).unwrap();
    }

    fn drop_connection(&self) {
        let conn = self.conn.lock().unwrap().take().unwrap();
        conn.shutdown(std::net::Shutdown::Both).unwrap();
        self.received.lock().unwrap().clear();
    }
}

fn attached(op: &OrmadOp, set: ProbeSet, all: bool, pids: &[u32]) -> bool {
    matches!(op, OrmadOp::Attach(a) if a.sets == [set] && a.selection.all == all
        && a.selection.pids == pids)
}

fn batch(pid: u32, n: u64) -> Vec<u8> {
    let mut out = Vec::new();
    for i in 0..n {
        let ev = orma_ev_callback_start {
            callback: 0x55,
            is_intra_process: 0,
            pad: 0,
        };
        records::encode_positioned(&mut out, pid, pid + 1, ORMA_EV_CALLBACK_START, i, &ev, &[]);
    }
    out
}

const TRACED: u32 = 4_000_042;
const OTHER: u32 = 4_000_077;

#[test]
fn ormad_follows_selection_and_recordings_and_its_loss_leaves_a_gap() {
    let dir = scratch("ormad");
    let server = Server::start(&dir, config(&dir));
    let mut c = server.client("orma");
    c.request(ClientOp::Subscribe {
        streams: vec![Stream::Window, Stream::EventLine],
    })
    .unwrap();
    assert_eq!(c.state.as_ref().unwrap().sources.ormad, OrmadLink::Absent);

    let fake = FakeOrmad::start(&dir.join("ormad.sock"));
    c.until_state(|s| s.sources.ormad == OrmadLink::Connected);
    until(|| fake.has(|o| matches!(o, OrmadOp::Window { window_s } if *window_s == 1.0)));
    until(|| fake.has(|o| attached(o, ProbeSet::Discovery, true, &[])));
    until(|| fake.has(|o| attached(o, ProbeSet::Sched, true, &[])));

    let (id, rec) = c.start(RecordOptions {
        method: Some(RecordMethod::Uprobe),
        targets: Some(Targets {
            all: false,
            pids: vec![TRACED],
            node: None,
            topic: None,
            exclude: None,
        }),
        ..options(&dir)
    });
    until(|| fake.has(|o| attached(o, ProbeSet::Hot, false, &[TRACED])));
    until(|| fake.has(|o| matches!(o, OrmadOp::Stream { on: true, pids } if *pids == [TRACED])));

    let usage = ProcUse {
        cpu_pct: Some(0.4),
        rss_bytes: Some(20 << 20),
    };
    let mut events = batch(TRACED, 3);
    events.extend(batch(OTHER, 2));
    events.extend(batch(TRACED, 1));
    fake.send(Kind::Events, &events);
    let bus = MemoryBus {
        util_pct: 26.0,
        clock_mhz: 3199,
        gbps: None,
    };
    let window = OrmadMessage::Window(OrmadWindow {
        seq: 1,
        t_mono_ns: 5,
        window_ns: 1_000_000_000,
        aggregates: vec![Aggregate {
            pid: TRACED,
            tid: 0,
            kind: 1,
            src: 1,
            entry: 0,
            key: 0x55,
            count: 4,
            sum: 400,
            max: 200,
            hist: vec![0; 40],
        }],
        bpf: Vec::new(),
        maps: Vec::new(),
        lost: [("ring".to_string(), 2), ("recursion".to_string(), 1)].into(),
        probes_missing: Vec::new(),
        usage: Some(usage.clone()),
        probe_changes: vec![ProbeChange {
            from_ns: 0,
            to_ns: orma_collectd::sys::mono_ns(),
            attach: true,
            prog: "rcl_publish".into(),
            pid: Some(TRACED),
            points: 1,
        }],
        memory_bus: Some(bus.clone()),
        rapl: Some(vec![RaplZone {
            name: "package-0".into(),
            watts: 21.5,
        }]),
    });
    fake.send(Kind::Json, &serde_json::to_vec(&window).unwrap());
    until(|| {
        let seen = server.seen.0.lock().unwrap();
        seen.records
            .iter()
            .filter(|r| r.0 == Method::Uprobe)
            .count()
            == 6
            && seen
                .aggregates
                .iter()
                .any(|(m, a)| *m == Method::Uprobe && a.count == 4)
    });

    // ormad's window ends collectd's, which carries ormad's usage and memory bus; the GB/s
    // depends on the board this runs on.
    let same = |b: &MemoryBus| (b.util_pct, b.clock_mhz) == (bus.util_pct, bus.clock_mhz);
    // And its RAPL zones, on a machine that has RAPL; elsewhere the reason it has none.
    let rapl = std::path::Path::new("/sys/class/powercap/intel-rapl:0").exists();
    let power = |p: &Power| {
        let zone = p
            .rails
            .iter()
            .any(|r| r.name == "package-0" && r.watts == 21.5);
        let none = p.missing.iter().any(|m| m.source == PowerSource::Rapl);
        if rapl { zone && !none } else { none }
    };
    c.until(|m| {
        matches!(m, ServerMessage::Window(w) if w.agent.ormad.as_ref() == Some(&usage)
            && w.host.as_ref().is_some_and(|h| h.memory_bus.as_ref().is_some_and(same)
                && h.power.as_ref().is_some_and(power)))
    });

    fake.drop_connection();
    c.until(|m| matches!(m, ServerMessage::EventLine(l) if l.kind == "ormad_lost"));
    c.until(|m| matches!(m, ServerMessage::State(s) if s.sources.ormad == OrmadLink::Lost));
    c.until_state(|s| s.sources.ormad == OrmadLink::Connected);
    // The usage of the lost ormad does not outlive it.
    c.until(|m| matches!(m, ServerMessage::Window(w) if w.agent.ormad.is_none()));
    assert_eq!(*fake.connections.lock().unwrap(), 2);
    until(|| fake.has(|o| attached(o, ProbeSet::Hot, false, &[TRACED])));

    c.stop(&id);
    until(|| fake.has(|o| *o == OrmadOp::Flush { drain_only: true }));
    until(|| fake.has(|o| matches!(o, OrmadOp::Stream { on: false, .. })));
    let m = meta(&rec);
    assert_eq!(m.methods_by_pid[&TRACED.to_string()], Method::Uprobe);
    assert_eq!(m.counts[&format!("p:{TRACED}:0")].events, 4);
    assert!(!m.counts.keys().any(|k| k.contains(&OTHER.to_string())));
    assert_eq!(m.drops.ormad_ring, 3);
    assert_eq!(m.counts["ormad"].lost, 3);
    assert_eq!(m.probe_changes.len(), 1);
    assert_eq!(m.gaps.len(), 1);
    assert_eq!(
        (m.gaps[0].source.as_str(), m.gaps[0].reason.as_str()),
        ("ormad", "ormad_lost")
    );
    assert!(m.gaps[0].to_ns > m.gaps[0].from_ns);
    let bytes = std::fs::read(rec.join("events/000.ormaev")).unwrap();
    let pids: Vec<u32> = records::positioned(&bytes[16..])
        .map(|r| r.unwrap().pid)
        .collect();
    assert_eq!(pids, [TRACED; 4]);
}

fn gettid() -> u32 {
    std::fs::read_link("/proc/thread-self")
        .unwrap()
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap()
}

fn checks(c: &mut Client, duration_s: f64) -> Vec<Check> {
    match c.request(ClientOp::Selfcheck { duration_s }) {
        Ok(ReplyBody::Selfcheck { checks }) => checks,
        other => panic!("selfcheck: {other:?}"),
    }
}

fn status(checks: &[Check], item: &str) -> Option<CheckStatus> {
    checks.iter().find(|c| c.item == item).map(|c| c.status)
}

#[test]
fn selfcheck_waits_for_ormad_and_carries_its_checks() {
    let dir = scratch("selfcheck");
    std::fs::create_dir_all(dir.join("shm")).unwrap();
    let pid = std::process::id();
    let shm = |starttime| {
        let backend = orma_common::shm::ORMA_BACKEND_SHM;
        FakeShm::create(
            &dir.join("shm"),
            pid,
            starttime,
            backend,
            Geometry::default(),
        )
        .unwrap()
    };
    // This process is no container's: its own file has no row, one of another start fails.
    let (own, stale) = (shm(own_starttime()), shm(1));
    own.claim(gettid()).unwrap();
    stale.claim(gettid()).unwrap();
    let server = Server::start(&dir, config(&dir));
    let mut c = server.client("orma");
    let alone = checks(&mut c, 3.0);
    assert_eq!(status(&alone, "ormad"), Some(CheckStatus::Unknown));
    assert_eq!(status(&alone, ORMAD_CHECK), None);
    let container = format!("container pid {pid} (preload)");
    let rows: Vec<&Check> = alone.iter().filter(|c| c.item == container).collect();
    assert_eq!(rows.len(), 1, "{alone:?}");
    assert_eq!(rows[0].status, CheckStatus::Fail);
    assert!(rows[0].detail.contains("no such process"));

    let fake = FakeOrmad::start(&dir.join("ormad.sock"));
    fake.answers_selfcheck.store(true, Ordering::Relaxed);
    c.until_state(|s| s.sources.ormad == OrmadLink::Connected);
    c.request(ClientOp::Select(Select {
        selection: Selection {
            all: false,
            pids: vec![TRACED],
            ..Default::default()
        },
        method_by_pid: Default::default(),
    }))
    .unwrap();
    let merged = checks(&mut c, 3.0);
    assert_eq!(status(&merged, "ormad"), Some(CheckStatus::Pass));
    assert_eq!(status(&merged, "lttng"), Some(CheckStatus::Unknown));
    assert_eq!(status(&merged, ORMAD_CHECK), Some(CheckStatus::Pass));
    until(|| {
        fake.has(|o| {
            *o == OrmadOp::Selfcheck {
                duration_s: 3.0,
                pids: vec![TRACED],
            }
        })
    });

    // ormad goes away with a selfcheck open: the reply comes without its checks.
    fake.answers_selfcheck.store(false, Ordering::Relaxed);
    let id = c.send(ClientOp::Selfcheck { duration_s: 3.0 });
    until(|| fake.has(|o| matches!(o, OrmadOp::Selfcheck { .. })));
    fake.drop_connection();
    let Ok(ReplyBody::Selfcheck { checks }) = c.answer(id) else {
        panic!("no selfcheck reply after ormad went away");
    };
    assert_eq!(status(&checks, "ormad"), Some(CheckStatus::Unknown));
    assert_eq!(status(&checks, ORMAD_CHECK), None);
}

#[test]
fn scheduler_records_reach_only_recordings_with_sched() {
    let dir = scratch("ormad_sched");
    let server = Server::start(&dir, config(&dir));
    let fake = FakeOrmad::start(&dir.join("ormad.sock"));
    let mut c = server.client("orma");
    c.until_state(|s| s.sources.ormad == OrmadLink::Connected);
    let targets = || {
        Some(Targets {
            all: false,
            pids: vec![TRACED],
            node: None,
            topic: None,
            exclude: None,
        })
    };
    let mut recs = Vec::new();
    for sched in [false, true] {
        let (id, d) = c.start(RecordOptions {
            method: Some(RecordMethod::Uprobe),
            targets: targets(),
            name: Some(format!("sched_{sched}")),
            sched: Some(sched),
            ..options(&dir)
        });
        recs.push((id, d));
    }
    until(|| fake.has(|o| matches!(o, OrmadOp::Stream { on: true, .. })));
    let mut events = batch(TRACED, 2);
    let switch = orma_ev_sched_switch {
        prev_state: 1,
        next_tid: 0,
        cpu: 3,
    };
    for i in 0..3 {
        records::encode_positioned(
            &mut events,
            TRACED,
            TRACED,
            ORMA_EV_SCHED_SWITCH,
            i,
            &switch,
            &[],
        );
    }
    events.extend(batch(TRACED, 1));
    fake.send(Kind::Events, &events);
    until(|| server.seen.0.lock().unwrap().records.len() >= 6);
    for (id, _) in &recs {
        c.stop(id);
        c.ended(id);
    }
    let entity = format!("p:{TRACED}:0");
    assert_eq!(meta(&recs[0].1).counts[&entity].events, 3);
    assert_eq!(meta(&recs[1].1).counts[&entity].events, 6);
}

#[test]
fn ormad_windows_end_the_windows() {
    let dir = scratch("ormad_clock");
    let server = Server::start(&dir, config(&dir));
    let fake = FakeOrmad::default();
    fake.period_ms.store(600, Ordering::Relaxed);
    let _ormad = fake.listen(&dir.join("ormad.sock"));
    let mut c = server.client("orma");
    c.until_state(|s| s.sources.ormad == OrmadLink::Connected);
    c.request(ClientOp::Configure(Configure {
        window_s: Some(0.2),
        bandwidth: None,
        sched: None,
        malloc: None,
        pss: None,
        expected_hz: None,
        gpu: None,
        dds: None,
        rmw: None,
        loss: None,
        futex: None,
        chains: None,
        latest_nodes: None,
    }))
    .unwrap();
    c.request(ClientOp::Subscribe {
        streams: vec![Stream::Window],
    })
    .unwrap();
    // The first window may start before ormad's; the rest follow ormad's 600 ms.
    for i in 0..4 {
        let ServerMessage::Window(w) = c.until(|m| matches!(m, ServerMessage::Window(_))) else {
            unreachable!()
        };
        if i > 0 {
            assert!(
                (500_000_000..700_000_000).contains(&w.window_ns),
                "window {i}: {} ns",
                w.window_ns
            );
        }
    }
}

#[test]
fn an_lttng_file_lends_its_current_callbacks_and_is_no_source() {
    let dir = scratch("lttng_words");
    std::fs::create_dir_all(dir.join("shm")).unwrap();
    let geometry = Geometry {
        n_threads: 4,
        table_entries: 0,
        ring_bytes: 0,
    };
    let pid = std::process::id();
    let shm = FakeShm::create(
        &dir.join("shm"),
        pid,
        own_starttime(),
        ORMA_BACKEND_LTTNG,
        geometry,
    )
    .unwrap();
    let tid = 4_242;
    let slot = shm.claim(tid).unwrap();
    shm.set_current(slot, 0x55, 1, 0);

    let server = Server::start(&dir, config(&dir));
    let fake = FakeOrmad::start(&dir.join("ormad.sock"));
    let mut c = server.client("orma");
    c.request(ClientOp::Subscribe {
        streams: vec![Stream::Window, Stream::EventLine],
    })
    .unwrap();
    // Rings and tables in a backend 2 file would count events next to the LTTng source. Made
    // after subscribing: the next scan reports it.
    let with_rings = FakeShm::create(
        &dir.join("shm"),
        OTHER,
        7,
        ORMA_BACKEND_LTTNG,
        Geometry::default(),
    )
    .unwrap();
    let rejected =
        c.until(|m| matches!(m, ServerMessage::EventLine(l) if l.kind == "shm_rejected"));
    let ServerMessage::EventLine(rejected) = rejected else {
        unreachable!()
    };
    assert!(
        rejected
            .text
            .contains(&with_rings.path().display().to_string())
    );
    let word = || {
        fake.ops().iter().rev().find_map(|o| match o {
            OrmadOp::Attach(a) if a.sets == [ProbeSet::Sched] => {
                a.user_words.get(&tid.to_string()).copied()
            }
            _ => None,
        })
    };
    until(|| word().is_some());
    // The address is the slot's cur_cb in this process, which maps the file.
    let mut cur = [0u8; 8];
    std::fs::File::open("/proc/self/mem")
        .unwrap()
        .read_exact_at(&mut cur, word().unwrap())
        .unwrap();
    assert_eq!(u64::from_le_bytes(cur), 0x55);
    assert_eq!(c.state.as_ref().unwrap().sources.preload_processes, 0);
    let options = || {
        let mut word = [0u8; 4];
        std::fs::File::open(shm.path())
            .unwrap()
            .read_exact_at(&mut word, offset_of!(orma_shm_header, options) as u64)
            .unwrap();
        u32::from_le_bytes(word)
    };
    assert_eq!(options(), 0);
    let gpu = Configure {
        window_s: None,
        bandwidth: None,
        sched: None,
        malloc: Some(true),
        pss: None,
        expected_hz: None,
        gpu: Some(true),
        dds: None,
        rmw: None,
        loss: None,
        futex: None,
        chains: None,
        latest_nodes: None,
    };
    c.request(ClientOp::Configure(gpu)).unwrap();
    until(|| options() == ORMA_OPTION_GPU);
    c.until(|m| matches!(m, ServerMessage::Window(_)));
    let seen = server.seen.0.lock().unwrap();
    assert!(!seen.records.iter().any(|r| r.0 == Method::Preload));
    assert!(!seen.aggregates.iter().any(|a| a.0 == Method::Preload));
}

#[test]
fn plan_changes_become_attach_detach_and_stream() {
    let pids = |p: &[u32]| Sel::pids(p.iter().copied());
    let old = Plan {
        window_s: Some(1.0),
        discovery: true,
        hot: pids(&[1, 2]),
        sched: Sel::All,
        ..Plan::default()
    };
    let new = Plan {
        window_s: Some(0.5),
        discovery: true,
        hot: pids(&[2, 3]),
        sched: pids(&[9]),
        stream: Sel::All,
        ..Plan::default()
    };
    let ops = requests(&old, &new);
    let json: Vec<String> = ops
        .iter()
        .map(|op| serde_json::to_string(op).unwrap())
        .collect();
    assert_eq!(
        json,
        [
            r#"{"op":"window","window_s":0.5}"#,
            r#"{"op":"detach","pids":[1],"sets":["hot"]}"#,
            r#"{"op":"attach","all":false,"pids":[2,3],"sets":["hot"],"user_words":{}}"#,
            r#"{"op":"detach","pids":[1],"sets":["rclcpp_symbols"]}"#,
            r#"{"op":"attach","all":false,"pids":[2,3],"sets":["rclcpp_symbols"],"user_words":{}}"#,
            r#"{"op":"detach","pids":[],"sets":["sched"]}"#,
            r#"{"op":"attach","all":false,"pids":[9],"sets":["sched"],"user_words":{}}"#,
            r#"{"op":"stream","on":true,"pids":[]}"#,
        ]
    );
    assert!(requests(&new, &new).is_empty());
    let off = requests(&new, &Plan::default());
    assert!(off.contains(&OrmadOp::Stream {
        on: false,
        pids: Vec::new()
    }));
    assert!(off.contains(&OrmadOp::Detach {
        pids: Vec::new(),
        sets: vec![ProbeSet::Discovery]
    }));
}

fn live(pid: u32, fqn: &str) -> (Process, Node) {
    let id = format!("p:{pid}:0");
    let process = Process {
        id: id.clone(),
        pid,
        ns_pid: None,
        comm: "node".into(),
        ros: None,
        methods_available: vec![Method::Uprobe],
        method: None,
        cpu_pct: None,
        rss_bytes: None,
        pss_bytes: None,
        rss_anon_bytes: None,
        rss_file_bytes: None,
        rss_shmem_bytes: None,
        fastdds_shm: None,
        shared_cpu_pct: None,
        threads: Vec::new(),
        nodes: Vec::new(),
        exited: false,
        cold: false,
        overflow: None,
        flux_gpu_wedged: None,
        cuda: None,
        gpu_mem_bytes: None,
    };
    let node = Node {
        id: format!("n:{pid}:0:a0"),
        fqn: fqn.into(),
        pid,
        cpu_pct: None,
        cpu_source: CpuSource::WallBound,
        busy_pct: None,
        cb_hz: None,
        callbacks: Vec::new(),
        malloc: None,
    };
    (process, node)
}

#[test]
fn a_node_name_selects_the_processes_of_its_nodes_as_they_appear() {
    let dir = scratch("names");
    let server = Server::start(&dir, config(&dir));
    let mut c = server.client("orma");
    c.request(ClientOp::Subscribe {
        streams: vec![Stream::Window, Stream::State],
    })
    .unwrap();
    let fake = FakeOrmad::start(&dir.join("ormad.sock"));
    c.until_state(|s| s.sources.ormad == OrmadLink::Connected);
    assert!(
        c.request(ClientOp::Select(Select {
            selection: Selection {
                node: Some("(".into()),
                ..Default::default()
            },
            method_by_pid: Default::default(),
        }))
        .is_err()
    );
    c.request(ClientOp::Select(Select {
        selection: Selection {
            node: Some("/cam/.*".into()),
            ..Default::default()
        },
        method_by_pid: Default::default(),
    }))
    .unwrap();
    {
        let mut seen = server.seen.0.lock().unwrap();
        let (p1, n1) = live(TRACED, "/cam/driver");
        let (p2, n2) = live(OTHER, "/talker");
        seen.processes = vec![p1, p2];
        seen.nodes = vec![n1, n2];
    }
    fake.send(
        Kind::Json,
        &serde_json::to_vec(&empty_ormad_window(1)).unwrap(),
    );
    c.until(|m| {
        matches!(m, ServerMessage::State(s) if s.monitor.selection.pids == [TRACED]
            && s.monitor.selection.node.as_deref() == Some("/cam/.*"))
    });
    until(|| fake.has(|o| attached(o, ProbeSet::Hot, false, &[TRACED])));
    assert!(!fake.has(|o| attached(o, ProbeSet::Hot, false, &[OTHER])));

    c.request(ClientOp::Select(Select {
        selection: Selection {
            exclude: Some("/talker".into()),
            ..Default::default()
        },
        method_by_pid: Default::default(),
    }))
    .unwrap();
    // All but the excluded: every other live process gets uprobe.
    let State { monitor, .. } = c.state.clone().unwrap();
    assert!(monitor.selection.all && monitor.selection.pids == [TRACED]);
    assert_eq!(monitor.selection.exclude.as_deref(), Some("/talker"));
}

#[test]
fn a_pid_settled_on_uprobe_moves_to_preload_when_its_file_appears() {
    let dir = scratch("settle");
    let server = Server::start(&dir, config(&dir));
    let mut c = server.client("orma");
    c.request(ClientOp::Subscribe {
        streams: vec![Stream::Window, Stream::State],
    })
    .unwrap();
    let fake = FakeOrmad::start(&dir.join("ormad.sock"));
    c.until_state(|s| s.sources.ormad == OrmadLink::Connected);
    let pid = std::process::id();
    c.request(ClientOp::Select(Select {
        selection: Selection {
            pids: vec![pid],
            ..Default::default()
        },
        method_by_pid: Default::default(),
    }))
    .unwrap();
    let method = |s: &State| s.monitor.method_by_pid.get(&pid.to_string()).copied();
    c.until_state(|s| method(s) == Some(Method::Uprobe));
    // The process reaches its first ROS event: its preload file appears.
    std::fs::create_dir_all(dir.join("shm")).unwrap();
    let geometry = Geometry {
        n_threads: 4,
        table_entries: 8,
        ring_bytes: 4096,
    };
    let _shm = FakeShm::create(
        &dir.join("shm"),
        pid,
        own_starttime(),
        ORMA_BACKEND_SHM,
        geometry,
    )
    .unwrap();
    // The fake ormad's windows drive the check.
    c.until_state(|s| method(s) == Some(Method::Preload));
    drop(fake);
}

#[test]
fn all_puts_uprobe_on_every_live_process_as_it_appears() {
    let dir = scratch("all");
    let server = Server::start(&dir, config(&dir));
    let mut c = server.client("orma");
    c.request(ClientOp::Subscribe {
        streams: vec![Stream::Window, Stream::State],
    })
    .unwrap();
    let fake = FakeOrmad::start(&dir.join("ormad.sock"));
    c.until_state(|s| s.sources.ormad == OrmadLink::Connected);
    c.request(ClientOp::Select(Select {
        selection: Selection {
            all: true,
            ..Default::default()
        },
        method_by_pid: Default::default(),
    }))
    .unwrap();
    {
        let mut seen = server.seen.0.lock().unwrap();
        let (p1, n1) = live(TRACED, "/cam/driver");
        let (p2, n2) = live(OTHER, "/talker");
        seen.processes = vec![p1, p2];
        seen.nodes = vec![n1, n2];
    }
    fake.send(
        Kind::Json,
        &serde_json::to_vec(&empty_ormad_window(1)).unwrap(),
    );
    until(|| fake.has(|o| attached(o, ProbeSet::Hot, false, &[TRACED, OTHER])));
    let State { monitor, .. } = c.state.clone().unwrap();
    assert!(monitor.selection.all);
}

#[test]
fn ormad_reads_the_executor_only_of_hot_processes_with_unnamed_callbacks() {
    let dir = scratch("unowned");
    let server = Server::start(&dir, config(&dir));
    let mut c = server.client("orma");
    server.seen.0.lock().unwrap().unowned = [TRACED, OTHER].into();
    let fake = FakeOrmad::start(&dir.join("ormad.sock"));
    c.until_state(|s| s.sources.ormad == OrmadLink::Connected);
    c.start(RecordOptions {
        method: Some(RecordMethod::Uprobe),
        targets: Some(Targets {
            all: false,
            pids: vec![TRACED],
            node: None,
            topic: None,
            exclude: None,
        }),
        ..options(&dir)
    });
    until(|| fake.has(|o| attached(o, ProbeSet::Names, false, &[TRACED])));
    server.seen.0.lock().unwrap().unowned.clear();
    until(|| {
        fake.has(|o| {
            matches!(o, OrmadOp::Detach { pids, sets } if *pids == [TRACED]
            && *sets == [ProbeSet::Names])
        })
    });
    assert!(!fake.has(|o| attached(o, ProbeSet::Names, false, &[OTHER])));
}

#[test]
fn gpu_dds_and_futex_probes_follow_the_recordings_that_ask() {
    let dir = scratch("ormad_futex");
    let server = Server::start(&dir, config(&dir));
    let fake = FakeOrmad::start(&dir.join("ormad.sock"));
    let mut c = server.client("orma");
    c.until_state(|s| s.sources.ormad == OrmadLink::Connected);
    let mut recs = Vec::new();
    for on in [false, true] {
        let (id, d) = c.start(RecordOptions {
            method: Some(RecordMethod::Uprobe),
            targets: Some(Targets {
                all: false,
                pids: vec![TRACED],
                node: None,
                topic: None,
                exclude: None,
            }),
            name: Some(format!("futex_{on}")),
            gpu: Some(on),
            dds: Some(on),
            rmw: Some(on),
            futex: Some(on),
            loss: Some(on),
            ..options(&dir)
        });
        recs.push((id, d));
    }
    for set in [
        ProbeSet::Gpu,
        ProbeSet::Dds,
        ProbeSet::Rmw,
        ProbeSet::Futex,
        ProbeSet::Loss,
    ] {
        until(|| fake.has(|o| attached(o, set, false, &[TRACED])));
    }
    {
        let seen = server.seen.0.lock().unwrap();
        assert!(seen.gpu && seen.loss);
        assert_eq!(seen.futex, Sel::pids([TRACED]));
    }
    let mut events = batch(TRACED, 2);
    let wait = orma_ev_futex_wait {
        uaddr: 0x10,
        duration_ns: 5000,
        op: 0,
        ret: 0,
    };
    for i in 0..3 {
        records::encode_positioned(
            &mut events,
            TRACED,
            TRACED,
            ORMA_EV_FUTEX_WAIT,
            i,
            &wait,
            &[],
        );
    }
    fake.send(Kind::Events, &events);
    until(|| server.seen.0.lock().unwrap().records.len() >= 5);
    for (id, _) in &recs {
        c.stop(id);
        c.ended(id);
    }
    let entity = format!("p:{TRACED}:0");
    assert_eq!(meta(&recs[0].1).counts[&entity].events, 2);
    assert_eq!(meta(&recs[1].1).counts[&entity].events, 5);
    until(|| !server.seen.0.lock().unwrap().gpu);
    assert!(!server.seen.0.lock().unwrap().loss);
}

/// ormad's records come later than the shared memory's: while its probes measure a process, chain
/// alarms wait for the window. They go only to the clients that take them.
#[test]
fn chain_alarms_wait_for_the_window_while_uprobes_measure_a_process() {
    let dir = scratch("alarm_uprobe");
    let server = Server::start(&dir, config(&dir));
    let fake = FakeOrmad::start(&dir.join("ormad.sock"));
    let mut c = server.client("orma");
    c.until_state(|s| s.sources.ormad == OrmadLink::Connected);
    c.request(ClientOp::Configure(Configure {
        chains: Some(vec![due_chain()]),
        ..no_change()
    }))
    .unwrap();
    c.request(ClientOp::Subscribe {
        streams: vec![Stream::ChainAlarm],
    })
    .unwrap();
    let settled = || server.seen.0.lock().unwrap().settled;
    let mut select = |method_by_pid: BTreeMap<String, Method>| {
        let selection = Selection {
            pids: vec![TRACED],
            ..Default::default()
        };
        c.request(ClientOp::Select(Select {
            selection,
            method_by_pid,
        }))
        .unwrap();
        thread::sleep(Duration::from_millis(100));
        let before = settled();
        thread::sleep(Duration::from_millis(200));
        settled() - before
    };
    assert!(select([(TRACED.to_string(), Method::Preload)].into()) > 10);
    assert_eq!(select([(TRACED.to_string(), Method::Uprobe)].into()), 0);
    assert!(fake.has(|o| attached(o, ProbeSet::Hot, false, &[TRACED])));

    let mut gui = server.client("rqt_orma");
    gui.request(ClientOp::Subscribe {
        streams: vec![Stream::Window],
    })
    .unwrap();
    let alarm = ChainAlarm {
        chain: "plan".into(),
        stage: 1,
        topic: "/b".into(),
        next_topic: "/c".into(),
        t_source_ns: 1,
        elapsed_ns: 7_000_000,
        constraint_ns: 5_000_000,
        deadline_ns: 20_000_000,
        overdue: false,
    };
    server.seen.0.lock().unwrap().alarms = vec![alarm.clone()];
    let came = c.until(|m| matches!(m, ServerMessage::ChainAlarm(_)));
    assert_eq!(came, ServerMessage::ChainAlarm(alarm));
    gui.until(|m| {
        assert!(!matches!(m, ServerMessage::ChainAlarm(_)));
        matches!(m, ServerMessage::Window(_)) && server.seen.0.lock().unwrap().alarms.is_empty()
    });
}
