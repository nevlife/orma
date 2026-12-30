//! The `LD_PRELOAD` source against `FakeShm`: arming, rings into the model and into
//! recordings, table differences, losses, and files of dead writers.

mod collectd;

use std::fs::File;
use std::mem::offset_of;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::time::{Duration, Instant};

use collectd::*;
use orma_collectd::sources::ormad::Sel;
use orma_common::events::*;
use orma_common::shm::*;
use orma_proto::fake::shm::{FakeShm, Geometry};
use orma_proto::msg::*;
use orma_proto::records;

const SMALL: Geometry = Geometry {
    n_threads: 4,
    table_entries: 8,
    ring_bytes: 4096,
};

fn writer(dir: &Path) -> FakeShm {
    std::fs::create_dir_all(dir.join("shm")).unwrap();
    FakeShm::create(
        &dir.join("shm"),
        std::process::id(),
        own_starttime(),
        ORMA_BACKEND_SHM,
        SMALL,
    )
    .unwrap()
}

fn header_u32(path: &Path, field: usize) -> u32 {
    let mut word = [0u8; 4];
    File::open(path)
        .unwrap()
        .read_exact_at(&mut word, field as u64)
        .unwrap();
    u32::from_le_bytes(word)
}

fn armed(shm: &FakeShm) -> bool {
    header_u32(shm.path(), offset_of!(orma_shm_header, armed)) != 0
}

fn callback_start(callback: u64) -> orma_ev_callback_start {
    orma_ev_callback_start {
        callback,
        is_intra_process: 0,
        pad: 0,
    }
}

fn entity() -> String {
    format!("p:{}:{}", std::process::id(), own_starttime())
}

fn pid_only(dir: &Path, method: RecordMethod) -> RecordOptions {
    RecordOptions {
        method: Some(method),
        targets: Some(Targets {
            all: false,
            pids: vec![std::process::id()],
            node: None,
            topic: None,
            exclude: None,
        }),
        ..options(dir)
    }
}

#[test]
fn armed_follows_clients_selection_and_recordings() {
    let dir = scratch("arm");
    let shm = writer(&dir);
    let server = Server::start(&dir, config(&dir));
    std::thread::sleep(Duration::from_millis(300));
    assert!(!armed(&shm), "nobody watches yet");

    let mut gui = server.client("rqt_orma");
    std::thread::sleep(Duration::from_millis(300));
    assert!(!armed(&shm), "connected but watching no windows");
    gui.request(ClientOp::Subscribe {
        streams: vec![Stream::Window],
    })
    .unwrap();
    until(|| armed(&shm));
    assert_eq!(gui.state.as_ref().unwrap().sources.preload_processes, 1);
    gui.request(ClientOp::Configure(Configure {
        window_s: None,
        bandwidth: None,
        sched: None,
        malloc: Some(true),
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
    let options = || header_u32(shm.path(), offset_of!(orma_shm_header, options));
    until(|| options() == ORMA_OPTION_MALLOC);
    gui.request(ClientOp::Configure(Configure {
        window_s: None,
        bandwidth: None,
        sched: None,
        malloc: None,
        pss: None,
        expected_hz: None,
        gpu: Some(true),
        dds: Some(true),
        rmw: Some(true),
        loss: Some(true),
        futex: None,
        chains: None,
        latest_nodes: None,
    }))
    .unwrap();
    let all = ORMA_OPTION_MALLOC | ORMA_OPTION_GPU | ORMA_OPTION_DDS | ORMA_OPTION_RMW;
    until(|| options() == all | ORMA_OPTION_LOSS);
    gui.request(ClientOp::Select(Select {
        selection: Selection {
            all: false,
            pids: vec![1],
            ..Default::default()
        },
        method_by_pid: Default::default(),
    }))
    .unwrap();
    until(|| !armed(&shm));
    gui.request(ClientOp::Select(Select {
        selection: Selection {
            all: true,
            pids: Vec::new(),
            ..Default::default()
        },
        method_by_pid: Default::default(),
    }))
    .unwrap();
    until(|| armed(&shm));
    drop(gui);
    until(|| !armed(&shm));

    let mut cli = server.client("orma");
    let (id, _) = cli.start(pid_only(&dir, RecordMethod::Preload));
    drop(cli);
    std::thread::sleep(Duration::from_millis(300));
    assert!(armed(&shm), "the recording keeps it armed");
    let mut cli = server.client("orma");
    cli.stop(&id);
    drop(cli);
    until(|| !armed(&shm));
    assert!(header_u32(shm.path(), offset_of!(orma_shm_header, reader_gen)) >= 3);
}

/// The targets of a recording of every process name no pid: its processes are those it took.
#[test]
fn a_recording_of_every_process_counts_the_threads_of_those_it_took() {
    let dir = scratch("all_threads");
    let shm = writer(&dir);
    let server = Server::start(&dir, config(&dir));
    let mut c = server.client("orma");
    let mut o = pid_only(&dir, RecordMethod::Preload);
    o.targets.as_mut().unwrap().all = true;
    o.targets.as_mut().unwrap().pids.clear();
    let (id, rec) = c.start(o);
    until(|| armed(&shm));
    let slot = shm.claim(4321).unwrap();
    assert!(shm.push(slot, ORMA_EV_CALLBACK_START, 1000, &callback_start(7), &[]));
    let me = std::process::id();
    until(|| !server.seen.0.lock().unwrap().records.is_empty());
    c.stop(&id);
    let m = meta(&rec);
    let threads = m.interference.unwrap().threads;
    let mine = threads.iter().find(|t| (t.pid, t.tid) == (me, me)).unwrap();
    // Counted from when the recording took the process, not from its start.
    let whole = std::fs::read_to_string(format!("/proc/{me}/schedstat")).unwrap();
    let whole: u64 = whole.split_whitespace().next().unwrap().parse().unwrap();
    assert!(mine.run_ns < whole, "{} {whole}", mine.run_ns);
}

#[test]
fn records_reach_the_model_and_the_recording() {
    let dir = scratch("rings");
    let shm = writer(&dir);
    let server = Server::start(&dir, config(&dir));
    let mut c = server.client("orma");
    let (id, rec) = c.start(pid_only(&dir, RecordMethod::Auto));
    until(|| armed(&shm));
    let slot = shm.claim(4321).unwrap();
    for i in 0..50 {
        assert!(shm.push(
            slot,
            ORMA_EV_CALLBACK_START,
            1000 + i,
            &callback_start(7),
            &[]
        ));
        if i % 10 == 9 {
            std::thread::sleep(Duration::from_millis(30));
        }
    }
    let preload = |s: &Seen| {
        s.records
            .iter()
            .filter(|(m, p, e)| {
                *m == Method::Preload && *p == std::process::id() && *e == ORMA_EV_CALLBACK_START
            })
            .count()
    };
    until(|| preload(&server.seen.0.lock().unwrap()) == 50);

    for v in [1000, 3000, 2000] {
        assert!(shm.add(slot, ORMA_AGG_CALLBACK, ORMA_SRC_ROS, 0, 7, v));
    }
    let rows = |s: &Seen| -> Vec<Aggregate> {
        s.aggregates
            .iter()
            .filter(|(m, a)| *m == Method::Preload && a.key == 7)
            .map(|(_, a)| a.clone())
            .collect()
    };
    until(|| !rows(&server.seen.0.lock().unwrap()).is_empty());
    assert!(shm.add(slot, ORMA_AGG_CALLBACK, ORMA_SRC_ROS, 0, 7, 500));
    until(|| rows(&server.seen.0.lock().unwrap()).len() == 2);
    let r = rows(&server.seen.0.lock().unwrap());
    assert_eq!(
        (r[0].tid, r[0].kind, r[0].count, r[0].sum, r[0].max),
        (4321, ORMA_AGG_CALLBACK, 3, 6000, 3000)
    );
    assert_eq!(
        (r[1].count, r[1].sum, r[1].max),
        (1, 500, 500),
        "a window's own max"
    );
    assert_eq!(r[1].hist.iter().sum::<u64>(), 1);

    c.stop(&id);
    let m = meta(&rec);
    assert_eq!(
        m.methods_by_pid[&std::process::id().to_string()],
        Method::Preload
    );
    assert_eq!(m.counts[&entity()].events, 50);
    let bytes = std::fs::read(rec.join("events/000.ormaev")).unwrap();
    let in_file: Vec<_> = records::positioned(&bytes[16..])
        .map(Result::unwrap)
        .collect();
    assert_eq!(in_file.len(), 50);
    assert!(in_file.iter().all(|r| r.tid == 4321));
    assert_eq!(in_file[49].header.t_mono_ns, 1049);
}

#[test]
fn init_records_from_before_a_recording_open_it() {
    let dir = scratch("init");
    let shm = writer(&dir);
    let slot = shm.claim(4321).unwrap();
    let node = orma_ev_rcl_node_init {
        node: 0x10,
        rmw_node: 0x11,
    };
    assert!(shm.push(slot, ORMA_EV_RCL_NODE_INIT, 900, &node, &[b"talker", b"/"]));
    assert!(!shm.push(slot, ORMA_EV_CALLBACK_START, 901, &callback_start(7), &[]));
    let server = Server::start(&dir, config(&dir));
    let init = |s: &Seen| s.records.iter().any(|r| r.2 == ORMA_EV_RCL_NODE_INIT);
    until(|| init(&server.seen.0.lock().unwrap()));

    let mut c = server.client("orma");
    let (id, rec) = c.start(pid_only(&dir, RecordMethod::Preload));
    until(|| armed(&shm));
    assert!(shm.push(slot, ORMA_EV_CALLBACK_START, 1000, &callback_start(7), &[]));
    let started = |s: &Seen| s.records.iter().any(|r| r.2 == ORMA_EV_CALLBACK_START);
    until(|| started(&server.seen.0.lock().unwrap()));
    c.stop(&id);
    let bytes = std::fs::read(rec.join("events/000.ormaev")).unwrap();
    let events: Vec<u16> = records::positioned(&bytes[16..])
        .map(|r| r.unwrap().header.event)
        .collect();
    assert_eq!(events, [ORMA_EV_RCL_NODE_INIT, ORMA_EV_CALLBACK_START]);
    assert_eq!(meta(&rec).counts[&entity()].events, 2);
}

#[test]
fn table_rows_anywhere_and_a_reused_slot_from_zero() {
    let dir = scratch("tables");
    let shm = writer(&dir);
    let server = Server::start(&dir, config(&dir));
    let mut c = server.client("orma");
    let (id, _) = c.start(pid_only(&dir, RecordMethod::Preload));
    until(|| armed(&shm));
    let rows = |s: &Seen, tid: u32| -> Vec<(u64, u64)> {
        let mut r: Vec<_> = s
            .aggregates
            .iter()
            .filter(|(m, a)| *m == Method::Preload && a.tid == tid)
            .map(|(_, a)| (a.key, a.count))
            .collect();
        r.sort_unstable();
        r
    };

    let slot = shm.claim(11).unwrap();
    for key in 1..=6 {
        for _ in 0..3 {
            assert!(shm.add(slot, ORMA_AGG_CALLBACK, ORMA_SRC_ROS, 0, key, 100));
        }
    }
    let want: Vec<(u64, u64)> = (1..=6).map(|k| (k, 3)).collect();
    until(|| rows(&server.seen.0.lock().unwrap(), 11) == want);

    shm.exit(slot);
    until(|| shm.claim(12) == Some(slot));
    for _ in 0..5 {
        assert!(shm.add(slot, ORMA_AGG_CALLBACK, ORMA_SRC_ROS, 0, 1, 100));
    }
    until(|| !rows(&server.seen.0.lock().unwrap(), 12).is_empty());
    assert_eq!(rows(&server.seen.0.lock().unwrap(), 12), vec![(1, 5)]);
    c.stop(&id);
}

fn process(id: &str, pid: u32) -> Process {
    Process {
        id: id.into(),
        pid,
        ns_pid: None,
        comm: "talker".into(),
        ros: None,
        methods_available: vec![Method::Preload],
        method: Some(Method::Preload),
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
    }
}

#[test]
fn overflow_counts_reach_the_window_and_outlive_a_reused_slot() {
    let dir = scratch("overflow");
    let shm = writer(&dir);
    let server = Server::start(&dir, config(&dir));
    server.seen.0.lock().unwrap().processes =
        vec![process(&entity(), std::process::id()), process("p:1:1", 1)];
    let mut c = server.client("rqt_orma");
    c.request(ClientOp::Subscribe {
        streams: vec![Stream::Window],
    })
    .unwrap();
    let mut shows = |threads, table, depth| {
        let want = Some(Overflow {
            threads,
            table,
            depth,
        });
        let start = Instant::now();
        let ServerMessage::Window(w) = c.until(|m| {
            assert!(start.elapsed() < WAIT, "no window with {want:?}");
            matches!(m, ServerMessage::Window(w) if w.processes[0].overflow == want)
        }) else {
            unreachable!()
        };
        assert_eq!(w.processes[1].overflow, None, "not a preload process");
    };
    shows(0, 0, 0);

    let slots: Vec<usize> = (0..4).map(|tid| shm.claim(tid).unwrap()).collect();
    assert!(shm.claim(9).is_none());
    let taken = (1..=u64::from(SMALL.table_entries) + 2)
        .filter(|key| shm.add(slots[0], ORMA_AGG_CALLBACK, ORMA_SRC_ROS, 0, *key, 100))
        .count();
    assert_eq!(taken, SMALL.table_entries as usize);
    shm.overflow_depth(slots[1]);
    shm.overflow_depth(slots[1]);
    shows(1, 2, 2);

    shm.exit(slots[1]);
    // Each claim before the reader frees the slot is one more thread without a slot.
    let mut refused = 0;
    until(|| {
        let slot = shm.claim(20);
        refused += u64::from(slot.is_none());
        slot == Some(slots[1])
    });
    shm.overflow_depth(slots[1]);
    shows(1 + refused, 2, 3);
}

#[test]
fn ring_drops_count_as_lost() {
    let dir = scratch("drops");
    let shm = writer(&dir);
    let server = Server::start(&dir, config(&dir));
    let mut c = server.client("orma");
    c.request(ClientOp::Subscribe {
        streams: vec![Stream::Window, Stream::EventLine],
    })
    .unwrap();
    let (id, rec) = c.start(pid_only(&dir, RecordMethod::Preload));
    until(|| armed(&shm));
    let slot = shm.claim(99).unwrap();
    let pushed = (0..2000)
        .filter(|i| shm.push(slot, ORMA_EV_CALLBACK_START, *i, &callback_start(1), &[]))
        .count() as u64;
    assert!(pushed < 2000);
    c.until(|m| matches!(m, ServerMessage::EventLine(l) if l.kind == "loss"));
    c.stop(&id);
    let counts = &meta(&rec).counts[&entity()];
    assert_eq!(counts.events, pushed);
    assert_eq!(counts.lost, 2000 - pushed);
    assert_eq!(meta(&rec).drops.shm_ring, 2000 - pushed);
    assert!(
        server
            .seen
            .0
            .lock()
            .unwrap()
            .broken
            .contains(std::process::id())
    );
}

/// Each time a process begins to write loss records, a number missing before says nothing.
#[test]
fn a_process_that_begins_to_write_losses_is_broken_for_a_window() {
    let dir = scratch("losses");
    let _shm = writer(&dir);
    let server = Server::start(&dir, config(&dir));
    let mut c = server.client("orma");
    let mut with = |loss: bool| {
        server.seen.0.lock().unwrap().broken = Sel::None;
        let mut o = pid_only(&dir, RecordMethod::Preload);
        o.loss = Some(loss);
        let (id, _) = c.start(o);
        std::thread::sleep(Duration::from_millis(300));
        c.stop(&id);
        server
            .seen
            .0
            .lock()
            .unwrap()
            .broken
            .contains(std::process::id())
    };
    assert_eq!([with(false), with(true), with(true)], [false, true, true]);
}

#[test]
fn what_the_ring_holds_at_stop_reaches_the_recording() {
    let dir = scratch("stop");
    let shm = writer(&dir);
    let server = Server::start(&dir, config(&dir));
    let mut c = server.client("orma");
    c.request(ClientOp::Subscribe {
        streams: vec![Stream::Window, Stream::EventLine],
    })
    .unwrap();
    let slot = shm.claim(99).unwrap();
    // A drain between the pushes and the stop would hide the loss, so several rounds.
    for round in 0..20 {
        let (id, rec) = c.start(pid_only(&dir, RecordMethod::Preload));
        until(|| armed(&shm));
        let pushed = (0..50)
            .filter(|i| shm.push(slot, ORMA_EV_CALLBACK_START, *i, &callback_start(1), &[]))
            .count() as u64;
        c.stop(&id);
        assert_eq!(meta(&rec).counts[&entity()].events, pushed, "round {round}");
    }
}

/// A writer that ends between two windows: its tables' counts since the last window still reach
/// the model, as its ring's records do.
#[test]
fn the_tables_of_a_writer_that_ended_reach_the_next_window() {
    let dir = scratch("ended_tables");
    let shm = writer(&dir);
    let server = Server::start(&dir, config(&dir));
    let mut c = server.client("orma");
    let (id, _) = c.start(pid_only(&dir, RecordMethod::Preload));
    until(|| armed(&shm));
    let configure = Configure {
        window_s: Some(5.0),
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
    };
    c.request(ClientOp::Configure(configure)).unwrap();
    let slot = shm.claim(11).unwrap();
    for _ in 0..7 {
        assert!(shm.add(slot, ORMA_AGG_CALLBACK, ORMA_SRC_ROS, 0, 0x77, 100));
    }
    let path = shm.path().to_path_buf();
    drop(shm);
    until(|| !path.exists());
    let counted = || {
        let seen = server.seen.0.lock().unwrap();
        seen.aggregates
            .iter()
            .filter(|(_, a)| a.key == 0x77)
            .map(|(_, a)| a.count)
            .sum::<u64>()
    };
    let deadline = Instant::now() + Duration::from_secs(15);
    while counted() < 7 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(counted(), 7);
    c.stop(&id);
}

#[test]
fn exited_slots_are_freed_and_dead_files_removed() {
    let dir = scratch("dead");
    std::fs::create_dir_all(dir.join("shm")).unwrap();
    let stale = FakeShm::create(&dir.join("shm"), 999_999, 1, ORMA_BACKEND_SHM, SMALL).unwrap();
    let stale_path = stale.path().to_path_buf();
    drop(stale);
    let shm = writer(&dir);
    shm.set_missing(ORMA_EV_RCL_WAIT_ENTER);
    let server = Server::start(&dir, config(&dir));
    let mut c = server.client("orma");
    c.request(ClientOp::Subscribe {
        streams: vec![Stream::Window, Stream::EventLine],
    })
    .unwrap();
    until(|| !stale_path.exists());

    let checks = c.request(ClientOp::Selfcheck { duration_s: 0.0 });
    let Ok(ReplyBody::Selfcheck { checks }) = checks else {
        panic!("{checks:?}")
    };
    let intercept = checks
        .iter()
        .find(|k| k.item == format!("intercept {}", entity()))
        .unwrap();
    assert_eq!(intercept.status, CheckStatus::Fail);
    assert!(intercept.detail.contains("rcl_wait_enter"));
    // A point that first resolves after the file was opened.
    shm.set_missing(ORMA_EV_DDS_SAMPLE);
    c.until(|m| {
        matches!(m, ServerMessage::Window(w)
            if w.agent.probes_missing.iter().any(|p| p.point == "dds_sample"))
    });

    let slots: Vec<usize> = (0..4).map(|tid| shm.claim(tid).unwrap()).collect();
    assert!(shm.claim(9).is_none());
    shm.exit(slots[0]);
    until(|| shm.claim(10) == Some(slots[0]));

    let path = shm.path().to_path_buf();
    drop(shm);
    c.until(|m| matches!(m, ServerMessage::EventLine(l) if l.kind == "process_exit"));
    assert!(!path.exists());
    until(|| {
        c.state.as_ref().unwrap().sources.preload_processes == 0 || {
            c.recv();
            false
        }
    });
}

#[test]
fn a_point_the_library_does_not_have_is_unknown_not_a_failure() {
    let dir = scratch("absent");
    let shm = writer(&dir);
    shm.set_absent(ORMA_EV_DDS_SAMPLE);
    let server = Server::start(&dir, config(&dir));
    let mut c = server.client("orma");
    c.request(ClientOp::Subscribe {
        streams: vec![Stream::Window],
    })
    .unwrap();
    let w = c.until(|m| {
        matches!(m, ServerMessage::Window(w)
            if w.agent.probes_missing.iter().any(|p| p.point == "dds_sample"))
    });
    let ServerMessage::Window(w) = w else {
        unreachable!()
    };
    let p = w
        .agent
        .probes_missing
        .iter()
        .find(|p| p.point == "dds_sample")
        .unwrap();
    assert!(p.reason.contains("does not have"), "{}", p.reason);

    let check = |c: &mut Client| {
        let Ok(ReplyBody::Selfcheck { checks }) =
            c.request(ClientOp::Selfcheck { duration_s: 0.0 })
        else {
            panic!()
        };
        checks
            .into_iter()
            .find(|k| k.item == format!("intercept {}", entity()))
            .unwrap()
    };
    let intercept = check(&mut c);
    assert_eq!(
        intercept.status,
        CheckStatus::Unknown,
        "{}",
        intercept.detail
    );
    assert!(intercept.detail.contains("dds_sample"));
    // A point that exists and could not be hooked still fails.
    shm.set_missing(ORMA_EV_RCL_WAIT_ENTER);
    c.until(|m| {
        matches!(m, ServerMessage::Window(w)
            if w.agent.probes_missing.iter().any(|p| p.point == "rcl_wait_enter"))
    });
    let intercept = check(&mut c);
    assert_eq!(intercept.status, CheckStatus::Fail);
    assert!(intercept.detail.contains("rcl_wait_enter"));
}

#[test]
fn a_damaged_ring_stops_that_file_only() {
    let dir = scratch("damaged");
    let shm = writer(&dir);
    let server = Server::start(&dir, config(&dir));
    let mut c = server.client("orma");
    c.request(ClientOp::Subscribe {
        streams: vec![Stream::Window, Stream::EventLine],
    })
    .unwrap();
    until(|| armed(&shm));
    let slot = shm.claim(5).unwrap();
    let head =
        ORMA_SHM_HEADER_SIZE + slot * SMALL.thread_size() + offset_of!(orma_thread_slot, ring_head);
    File::options()
        .write(true)
        .open(shm.path())
        .unwrap()
        .write_all_at(&(1u64 << 40).to_le_bytes(), head as u64)
        .unwrap();
    c.until(|m| matches!(m, ServerMessage::EventLine(l) if l.kind == "shm_corrupt"));
    until(|| !armed(&shm));
}

/// A second orma-collectd of the same user finds the file held by the first: it says so in each
/// window and recording, instead of recording empty windows silently.
#[test]
fn a_file_another_reader_holds_is_named_in_the_windows_and_the_recording() {
    let dir = scratch("held");
    let shm = writer(&dir);
    let first = Server::start(&dir, config(&dir));
    let mut a = first.client("orma");
    a.request(ClientOp::Subscribe {
        streams: vec![Stream::Window],
    })
    .unwrap();
    until(|| armed(&shm));
    let other = scratch("held_second");
    let second = Server::start(
        &other,
        orma_collectd::server::Config {
            shm_dir: dir.join("shm"),
            ..config(&other)
        },
    );
    let mut b = second.client("orma");
    b.request(ClientOp::Subscribe {
        streams: vec![Stream::Window],
    })
    .unwrap();
    let (_, rec) = b.start(pid_only(&other.join("rec"), RecordMethod::Preload));
    let held = |m: &ProbeMissing| m.pid == Some(std::process::id()) && m.point == "shm_reader";
    b.until(|m| matches!(m, ServerMessage::Window(w) if w.agent.probes_missing.iter().any(held)));
    until(|| meta(&rec).probes_missing.iter().any(held));
}

/// Every missing probe of a window that concerns a recording reaches its meta, so `orma record
/// show` names what the report names: here `--bandwidth` on a process not on uprobes.
#[test]
fn the_missing_probes_of_the_windows_reach_the_recording() {
    let dir = scratch("missing_all");
    let server = Server::start(&dir, config(&dir));
    server.seen.0.lock().unwrap().processes = vec![process(&entity(), std::process::id())];
    let mut c = server.client("orma");
    c.request(ClientOp::Subscribe {
        streams: vec![Stream::Window],
    })
    .unwrap();
    let options = RecordOptions {
        bandwidth: Some(true),
        ..pid_only(&dir.join("rec"), RecordMethod::Auto)
    };
    let (id, rec) = c.start(options);
    let size =
        |m: &ProbeMissing| m.pid == Some(std::process::id()) && m.point == "dds_serialized_size";
    c.until(|m| matches!(m, ServerMessage::Window(w) if w.agent.probes_missing.iter().any(size)));
    // The meta is written every 10 s and at the end.
    c.stop(&id);
    assert!(meta(&rec).probes_missing.iter().any(size));
}

/// A process's life reaches the clients in `state` before the first window that lists it; one
/// left out of the windows while it runs stays alive, and one listed as exited ends (design
/// 20.17.11).
#[test]
fn the_state_holds_each_life_before_the_window_that_lists_it() {
    let dir = scratch("lives");
    let server = Server::start(&dir, config(&dir));
    let mut c = server.client("orma");
    c.request(ClientOp::Subscribe {
        streams: vec![Stream::State, Stream::Window],
    })
    .unwrap();
    let me = || process(&entity(), std::process::id());
    server.seen.0.lock().unwrap().processes = vec![me()];
    let life = |s: &State, ended| s.lives.iter().any(|l| l.id == entity() && l.ended == ended);
    let mut lived = false;
    c.waiting_for = "a window that lists this process".into();
    c.until(|m| match m {
        ServerMessage::State(s) => {
            lived |= life(s, false);
            false
        }
        ServerMessage::Window(w) => !w.processes.is_empty(),
        _ => false,
    });
    assert!(lived, "the window came first");
    server.seen.0.lock().unwrap().processes.clear();
    let windows = server.seen.0.lock().unwrap().windows;
    until(|| server.seen.0.lock().unwrap().windows > windows + 2);
    let mut s = server.client("orma");
    assert!(
        life(s.state.as_ref().unwrap(), false),
        "left out but running"
    );
    server.seen.0.lock().unwrap().processes = vec![Process {
        exited: true,
        ..me()
    }];
    s.request(ClientOp::Subscribe {
        streams: vec![Stream::State],
    })
    .unwrap();
    s.until_state(|st| life(st, true));
}

/// A server whose client takes the alarms of `chain` (on `/a`, `/b`, `/c`) in windows of a minute,
/// and the writer's slots of threads 4321 and 4322 with publishers of `/a` and `/b` in node `n`.
fn alarm_server(dir: &Path, shm: &FakeShm, chain: ChainSpec) -> (Server, Client, [usize; 2]) {
    let model = orma_collectd::model::Model::live();
    let server = Server::with(dir, config(dir), model, Counting::default());
    let mut c = server.client("orma");
    c.request(ClientOp::Configure(Configure {
        window_s: Some(60.0),
        chains: Some(vec![chain]),
        ..no_change()
    }))
    .unwrap();
    c.request(ClientOp::Subscribe {
        streams: vec![Stream::ChainAlarm],
    })
    .unwrap();
    until(|| armed(shm));

    let slots = [4321, 4322].map(|tid| shm.claim(tid).unwrap());
    let begin = orma_collectd::sys::mono_ns();
    let node = orma_ev_rcl_node_init {
        node: 0xa0,
        rmw_node: 0,
    };
    let names: [&[u8]; 2] = [b"n", b"/"];
    assert!(shm.push(slots[0], ORMA_EV_RCL_NODE_INIT, begin, &node, &names));
    for (i, topic) in (0..).zip(["/a", "/b"]) {
        let publisher = orma_ev_rcl_topic_init {
            handle: 0x10 + i,
            node: 0xa0,
            rmw_handle: 0x20 + i,
            queue_depth: 10,
        };
        let event = ORMA_EV_RCL_PUBLISHER_INIT;
        assert!(shm.push(slots[0], event, begin + 1, &publisher, &[topic.as_bytes()]));
    }
    (server, c, slots)
}

/// A publish at `t` on topic `i` of `alarm_server`, by its thread `i`.
fn publish_on(shm: &FakeShm, slots: [usize; 2], i: usize, t: u64) {
    let call = orma_ev_publish {
        publisher: 0x10 + i as u64,
        message: 1,
        stamp: 0,
    };
    let ret = orma_ev_rmw_publish_ret {
        rmw_publisher: 0x20 + i as u64,
        message: 1,
        stamp: 0,
        real_ns: t as i64,
        duration_ns: 0,
        ret: 0,
        pad: 0,
    };
    assert!(shm.push(slots[i], ORMA_EV_RCL_PUBLISH, t, &call, &[]));
    assert!(shm.push(slots[i], ORMA_EV_RMW_PUBLISH_RET, t, &ret, &[]));
}

fn next_alarm(c: &mut Client) -> ChainAlarm {
    let ServerMessage::ChainAlarm(a) = c.until(|m| matches!(m, ServerMessage::ChainAlarm(_)))
    else {
        unreachable!()
    };
    a
}

/// What came after the last window of a recording is not in the first of the next one.
#[test]
fn a_recordings_first_window_holds_nothing_from_before_it() {
    let dir = scratch("two_recordings");
    let shm = writer(&dir);
    let model = orma_collectd::model::Model::live();
    let server = Server::with(&dir, config(&dir), model, Counting::default());
    let mut c = server.client("orma");
    let window_s = |c: &mut Client, s| {
        c.request(ClientOp::Configure(Configure {
            window_s: Some(s),
            ..no_change()
        }))
        .unwrap();
    };
    window_s(&mut c, 60.0);
    let (id, _) = c.start(pid_only(&dir, RecordMethod::Preload));
    until(|| armed(&shm));
    let slots = [4321, 4322].map(|tid| shm.claim(tid).unwrap());
    let begin = orma_collectd::sys::mono_ns();
    let names: [&[u8]; 2] = [b"n", b"/"];
    let node = orma_ev_rcl_node_init {
        node: 0xa0,
        rmw_node: 0,
    };
    assert!(shm.push(slots[0], ORMA_EV_RCL_NODE_INIT, begin, &node, &names));
    let publisher = orma_ev_rcl_topic_init {
        handle: 0x10,
        node: 0xa0,
        rmw_handle: 0x20,
        queue_depth: 10,
    };
    let event = ORMA_EV_RCL_PUBLISHER_INIT;
    assert!(shm.push(slots[0], event, begin + 1, &publisher, &[b"/a"]));
    for i in 0..5 {
        publish_on(&shm, slots, 0, begin + 2 + i);
        assert!(shm.add(slots[0], ORMA_AGG_CALLBACK, ORMA_SRC_ROS, 0, 0x77, 100));
    }
    c.stop(&id);
    until(|| !armed(&shm));

    window_s(&mut c, 0.3);
    let (id, rec) = c.start(pid_only(&dir, RecordMethod::Preload));
    until(|| armed(&shm));
    publish_on(&shm, slots, 0, orma_collectd::sys::mono_ns());
    let line = || {
        let text = std::fs::read_to_string(rec.join("windows.jsonl")).unwrap_or_default();
        let whole = text.split_inclusive('\n').find(|l| l.ends_with('\n'));
        whole.map(|l| serde_json::from_str::<WindowLine>(l).unwrap())
    };
    until(|| line().is_some());
    let w = line().unwrap().snap;
    let a = w.topics.iter().find(|t| t.id == "topic:ros:/a").unwrap();
    // As in the first recording, a window the process was armed in has no rate.
    assert_eq!(a.pub_hz, None);
    let ran = |c: &&Callback| c.duration.as_ref().is_some_and(|d| d.n > 0);
    assert_eq!(w.callbacks.iter().filter(ran).count(), 0);
    c.stop(&id);
}

/// Two late starts of stage 1 around one in time, in windows of a minute: each alarm comes
/// without waiting for its window, and a client that takes only alarms arms the process.
#[test]
fn a_late_stage_start_reaches_the_client_before_the_window_closes() {
    const MS: u64 = 1_000_000;
    let dir = scratch("alarm");
    let shm = writer(&dir);
    let (_server, mut c, slots) = alarm_server(&dir, &shm, due_chain());
    let mut late = Vec::new();
    for ms in [7, 4, 9] {
        std::thread::sleep(Duration::from_millis(20));
        let t = orma_collectd::sys::mono_ns() - 10 * MS;
        publish_on(&shm, slots, 0, t);
        publish_on(&shm, slots, 1, t + ms * MS);
        if ms > 5 {
            let a = next_alarm(&mut c);
            late.push((a.t_source_ns == t, a));
        }
    }
    for ((source, a), elapsed_ms) in late.iter().zip([7, 9]) {
        assert!(source, "{a:?}");
        assert_eq!(
            (a.stage, a.elapsed_ns, a.overdue),
            (1, elapsed_ms * MS, false)
        );
        assert_eq!((a.constraint_ns, a.deadline_ns), (5 * MS as i64, 20 * MS));
        let names = (a.chain.as_str(), a.topic.as_str(), a.next_topic.as_str());
        assert_eq!(names, ("plan", "/b", "/c"));
    }
    assert!(c.windows.is_empty());
}

/// With `overdue`, a source whose stage 1 never publishes alarms once its 5 ms pass, long before
/// the window of a minute closes; a late publish of it afterwards sends nothing more.
#[test]
fn a_stage_that_never_starts_reaches_the_client_before_the_window_closes() {
    const MS: u64 = 1_000_000;
    let dir = scratch("overdue");
    let shm = writer(&dir);
    let mut chain = due_chain();
    chain.deadline.as_mut().unwrap().overdue = true;
    let (_server, mut c, slots) = alarm_server(&dir, &shm, chain);
    let t = orma_collectd::sys::mono_ns();
    publish_on(&shm, slots, 0, t);
    let a = next_alarm(&mut c);
    let came = orma_collectd::sys::mono_ns();
    assert!(came > t + 5 * MS, "an alarm before its constraint: {a:?}");
    assert_eq!((a.t_source_ns, a.stage, a.overdue), (t, 1, true));
    assert_eq!((a.elapsed_ns, a.constraint_ns), (5 * MS + 1, 5 * MS as i64));
    assert_eq!((a.topic.as_str(), a.next_topic.as_str()), ("/b", "/c"));
    publish_on(&shm, slots, 1, orma_collectd::sys::mono_ns());
    // A second source, on time, shows the first's late publish was handled without an alarm.
    let t = orma_collectd::sys::mono_ns();
    publish_on(&shm, slots, 0, t);
    let a = next_alarm(&mut c);
    assert_eq!((a.t_source_ns, a.stage, a.overdue), (t, 1, true));
    assert!(c.windows.is_empty());
}

/// Records are handled ahead of the window only for a client that takes alarms of a chain with a
/// deadline.
#[test]
fn records_wait_for_the_window_without_a_reader_of_alarms() {
    let dir = scratch("settle");
    let server = Server::start(&dir, config(&dir));
    let settled = || server.seen.0.lock().unwrap().settled;
    let mut c = server.client("orma");
    let subscribe = |c: &mut Client, streams| {
        c.request(ClientOp::Subscribe { streams }).unwrap();
        // One pass of the main loop may still be under way.
        std::thread::sleep(Duration::from_millis(100));
        let before = settled();
        std::thread::sleep(Duration::from_millis(200));
        settled() - before
    };
    let mut plain = due_chain();
    plain.deadline = None;
    let configure = |chain| {
        ClientOp::Configure(Configure {
            chains: Some(vec![chain]),
            ..no_change()
        })
    };
    c.request(configure(plain)).unwrap();
    assert_eq!(subscribe(&mut c, vec![Stream::ChainAlarm]), 0);
    c.request(configure(due_chain())).unwrap();
    assert_eq!(subscribe(&mut c, vec![Stream::Window]), 0);
    assert!(subscribe(&mut c, vec![Stream::ChainAlarm]) > 10);
}
