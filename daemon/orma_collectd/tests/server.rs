//! orma-collectd's client protocol and recording lifecycle, in process.

mod collectd;

use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use collectd::*;
use orma_collectd::server::Exit;
use orma_proto::frame;
use orma_proto::msg::*;

fn golden_requests() -> Vec<(String, ClientRequest)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../common/orma_proto/golden/client");
    let mut all: Vec<(String, ClientRequest)> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .map(|p| {
            let text = std::fs::read(&p).unwrap();
            let name = p.file_stem().unwrap().to_string_lossy().into_owned();
            (name, parse_request(&text).unwrap())
        })
        .collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    all
}

/// What a failed wait for the server prints: a spinning thread with the ticks it used, a parked one
/// asleep.
#[test]
fn a_thread_snapshot_tells_a_busy_thread_from_a_blocked_one() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    let stop = Arc::new(AtomicBool::new(false));
    let spin = Arc::clone(&stop);
    let (started, running) = std::sync::mpsc::channel();
    let busy = std::thread::Builder::new()
        .name("orma-busy".into())
        .spawn(move || {
            started.send(()).unwrap();
            while !spin.load(Ordering::Relaxed) {}
        })
        .unwrap();
    running.recv().unwrap();
    let (parking, parked) = std::sync::mpsc::channel();
    let idle = std::thread::Builder::new()
        .name("orma-idle".into())
        .spawn(move || {
            parking.send(()).unwrap();
            std::thread::park();
        })
        .unwrap();
    parked.recv().unwrap();
    let text = threads();
    stop.store(true, Ordering::Relaxed);
    busy.join().unwrap();
    idle.thread().unpark();
    idle.join().unwrap();
    let line = |name: &str| text.lines().find(|l| l.contains(name)).unwrap().to_owned();
    assert!(line("orma-busy: R").contains(" ticks in 200 ms"), "{text}");
    assert!(
        !line("orma-busy").contains(": R, 0 ticks") && !line("orma-busy").contains("new"),
        "{text}"
    );
    assert!(line("orma-idle").contains(": S, 0 ticks"), "{text}");
}

#[test]
fn hello_first_then_every_op_is_answered() {
    let dir = scratch("protocol");
    let server = Server::start(&dir, config(&dir));

    let mut early = Client::raw(&server.socket);
    let id = early.send(ClientOp::RecordList);
    assert_eq!(early.answer(id).unwrap_err().code, code::BAD_REQUEST);
    frame::write(
        &mut early.stream,
        frame::Kind::Json,
        br#"{"op":"fly","id":4}"#,
    )
    .unwrap();
    assert_eq!(early.answer(4).unwrap_err().code, code::UNKNOWN_OP);

    let mut old = Client::raw(&server.socket);
    old.send(ClientOp::Hello(Hello {
        proto: [PROTO[0] + 1, 0],
        client: "old".into(),
        pid: 1,
    }));
    let ServerMessage::Error(e) = old.recv() else {
        panic!("no error")
    };
    assert_eq!(e.code, code::PROTO_MAJOR);
    assert!(frame::read(&mut old.stream).unwrap().is_none(), "closed");

    let mut c = server.client("golden");
    let mut answered = 0;
    for (name, request) in golden_requests() {
        if matches!(request.op, ClientOp::Hello(_) | ClientOp::Bye) {
            continue;
        }
        let id = c.send(request.op);
        // Paths in the goldens (/home/u) do not exist here: an error is still an answer.
        let _ = c.answer(id);
        answered += 1;
        assert!(!name.is_empty());
    }
    assert_eq!(answered, golden_requests().len() - 2);
    c.send(ClientOp::Bye);
    assert!(frame::read(&mut c.stream).unwrap().is_none(), "bye closes");
}

#[test]
fn select_and_configure_reach_every_client() {
    let dir = scratch("select");
    let server = Server::start(&dir, config(&dir));
    let mut gui = server.client("rqt_orma");
    let mut cli = server.client("orma");
    let mut methods = std::collections::BTreeMap::new();
    methods.insert("4021".to_string(), Method::Uprobe);
    let select = Select {
        selection: Selection {
            all: false,
            pids: vec![4021, 4022],
            ..Default::default()
        },
        method_by_pid: methods,
    };
    cli.request(ClientOp::Select(select)).unwrap();
    let s = gui.until(|m| matches!(m, ServerMessage::State(s) if !s.monitor.selection.all));
    let ServerMessage::State(s) = s else { panic!() };
    assert_eq!(s.monitor.selection.pids, [4021, 4022]);
    assert_eq!(s.monitor.method_by_pid["4021"], Method::Uprobe);

    let configure = Configure {
        window_s: Some(0.5),
        bandwidth: None,
        sched: Some(false),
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
    gui.request(ClientOp::Configure(configure)).unwrap();
    cli.until(|m| matches!(m, ServerMessage::State(s) if s.monitor.window_s == 0.5));
    assert!(!cli.state.as_ref().unwrap().monitor.sched);

    let bad = Configure {
        window_s: Some(0.0),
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
    assert_eq!(
        gui.request(ClientOp::Configure(bad)).unwrap_err().code,
        code::BAD_REQUEST
    );

    gui.request(ClientOp::Subscribe {
        streams: vec![Stream::Window],
    })
    .unwrap();
    gui.until(|m| matches!(m, ServerMessage::Window(w) if !w.replay));
    let detail = gui.request(ClientOp::Detail {
        entity: "p:1:2".into(),
        what: DetailWhat::Hist,
    });
    assert!(matches!(detail, Ok(ReplyBody::Detail(_))));
}

/// The `host` stream carries the machine's usage and arms nothing: monitoring stays off and no
/// window comes.
#[test]
fn the_host_stream_does_not_monitor() {
    let dir = scratch("host_stream");
    let server = Server::start(&dir, config(&dir));
    let mut list = server.client("orma-app");
    list.request(ClientOp::Subscribe {
        streams: vec![Stream::State, Stream::Host],
    })
    .unwrap();
    list.waiting_for = "a host message".into();
    let ServerMessage::Host(usage) = list.until(|m| matches!(m, ServerMessage::Host(_))) else {
        unreachable!()
    };
    assert!(usage.usage.cpu_pct.is_some() && !usage.usage.cpus.is_empty());
    assert!(usage.usage.memory.is_some());
    assert!(list.windows.is_empty());
    assert!(!list.state.as_ref().unwrap().monitor.running);
}

#[test]
fn a_recording_outlives_its_client_and_any_client_stops_it() {
    let dir = scratch("outlive");
    let server = Server::start(&dir, config(&dir));
    let records = dir.join("rec");

    let mut gui = server.client("rqt_orma");
    let (id, rec_dir) = gui.start(options(&records));
    assert!(rec_dir.starts_with(&records));
    drop(gui);
    std::thread::sleep(Duration::from_millis(300));

    let mut cli = server.client("orma");
    let r = cli
        .recording(&id)
        .expect("the new client sees the recording");
    assert_eq!(r.state, RecordState::Recording);
    assert_eq!(r.owner.client, "rqt_orma");
    assert_eq!(r.owner.pid, std::process::id());
    assert_eq!(r.limits.max_duration_s, 3 * 3600);
    // 100 GiB, or the free space over the disk floor where that is less (a small /tmp).
    let free = free_bytes(&records);
    let cap = free.saturating_sub(r.limits.disk_floor_bytes);
    let want = (100u64 << 30).min(cap);
    assert!(
        r.limits.max_bytes.abs_diff(want) < 64 << 20,
        "{} {want}",
        r.limits.max_bytes
    );
    assert!(r.limits.disk_floor_bytes >= 2 << 30);

    let Ok(ReplyBody::Recordings { recordings }) = cli.request(ClientOp::RecordList) else {
        panic!("no list")
    };
    assert_eq!(recordings.len(), 1);

    cli.stop(&id);
    let r = cli.recording(&id).unwrap();
    assert_eq!(r.state, RecordState::Finalized);
    assert_eq!(r.end_reason, Some(EndReason::UserStop));
    let m = meta(&rec_dir);
    assert_eq!(m.state, RecordState::Finalized);
    assert_eq!(m.end_reason, Some(EndReason::UserStop));
    assert_eq!(m.owner.client, "rqt_orma");
    assert!(m.ended.is_some());
    assert_eq!(
        m.files,
        ["events/000.ormaev", "windows.jsonl", "event_lines.jsonl"]
    );
    for system in [&m.system_start, &m.system_end] {
        assert!(system.contains_key("kernel.release") && system.contains_key("clocksource"));
    }
    let i = m.interference.as_ref().unwrap();
    // A container's runtime masks /proc/interrupts with an empty file.
    let masked = std::fs::read_to_string("/proc/interrupts").is_ok_and(|t| t.is_empty());
    assert!((masked || i.interrupts.contains_key("dev")) && !i.softirqs.is_empty());
    let events = std::fs::read(rec_dir.join("events/000.ormaev")).unwrap();
    assert_eq!(&events[..8], b"ORMAEV1\0");
    assert!(!rec_dir.join("meta.json.tmp").exists());

    let shown = cli.request(ClientOp::RecordShow {
        record_id: Some(id.clone()),
        dir: None,
    });
    let Ok(ReplyBody::RecordShow { table }) = shown else {
        panic!("{shown:?}")
    };
    assert_eq!(table.end_reason, Some(EndReason::UserStop));
    assert_eq!(
        cli.request(ClientOp::RecordStop { record_id: id })
            .unwrap_err()
            .code,
        code::BAD_REQUEST
    );
}

#[test]
fn a_recording_with_pss_reads_pss_until_it_ends() {
    let dir = scratch("pss");
    let server = Server::start(&dir, config(&dir));
    let mut c = server.client("orma");
    let (plain, plain_dir) = c.start(options(&dir.join("rec")));
    assert!(!server.seen.0.lock().unwrap().pss);
    assert_eq!(meta(&plain_dir).options.pss, Some(false));
    let (id, rec_dir) = c.start(RecordOptions {
        pss: Some(true),
        ..options(&dir.join("rec"))
    });
    assert!(server.seen.0.lock().unwrap().pss);
    assert_eq!(meta(&rec_dir).options.pss, Some(true));
    c.stop(&id);
    assert!(!server.seen.0.lock().unwrap().pss);
    c.stop(&plain);
}

#[test]
fn at_most_four_recordings() {
    let dir = scratch("four");
    let server = Server::start(&dir, config(&dir));
    let mut c = server.client("orma");
    let ids: Vec<String> = (0..4)
        .map(|_| c.start(options(&dir.join("rec"))).0)
        .collect();
    let fifth = c.request(ClientOp::RecordStart(options(&dir.join("rec"))));
    assert!(fifth.unwrap_err().message.contains("4 recordings"));
    c.stop(&ids[0]);
    c.start(options(&dir.join("rec")));
}

#[test]
fn limits_always_exist() {
    let dir = scratch("nolimit");
    let mut cfg = config(&dir);
    cfg.caps.max_duration_s = 60;
    let server = Server::start(&dir, cfg);
    let mut c = server.client("orma");
    for o in [
        RecordOptions {
            max_duration_s: Some(0),
            ..options(&dir)
        },
        RecordOptions {
            max_bytes: Some(0),
            ..options(&dir)
        },
        RecordOptions {
            max_duration_s: Some(61),
            ..options(&dir)
        },
        RecordOptions {
            max_bytes: Some(u64::MAX),
            ..options(&dir)
        },
        RecordOptions {
            method: Some(RecordMethod::Lttng),
            ..options(&dir)
        },
    ] {
        let e = c.request(ClientOp::RecordStart(o)).unwrap_err();
        assert_eq!(e.code, code::BAD_REQUEST, "{}", e.message);
    }
    let named = RecordOptions {
        name: Some("run1".into()),
        kind: Some(RecordKind::Windows),
        ..options(&dir)
    };
    let (id, rec) = c.start(named.clone());
    assert_eq!(rec, dir.join("run1"));
    assert_eq!(c.recording(&id).unwrap().limits.max_duration_s, 60);
    assert!(
        c.request(ClientOp::RecordStart(named)).is_err(),
        "same name"
    );
}

#[test]
fn duration_and_size_limits_end_recordings() {
    let dir = scratch("limits");
    let server = Server::start(&dir, config(&dir));
    let mut c = server.client("orma");
    c.request(ClientOp::Subscribe {
        streams: vec![Stream::EventLine],
    })
    .unwrap();
    c.request(ClientOp::Configure(Configure {
        window_s: Some(0.05),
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

    let started = Instant::now();
    let (long, long_dir) = c.start(RecordOptions {
        kind: Some(RecordKind::Windows),
        ..options(&dir)
    });
    let (short, short_dir) = c.start(RecordOptions {
        max_duration_s: Some(1),
        ..options(&dir)
    });
    let (small, small_dir) = c.start(RecordOptions {
        kind: Some(RecordKind::Windows),
        max_bytes: Some(16000),
        ..options(&dir)
    });
    let r = c.ended(&small);
    assert_eq!(r.end_reason, Some(EndReason::MaxSize));
    assert!(r.bytes >= 16000);
    let r = c.ended(&short);
    let took = started.elapsed();
    assert_eq!(r.end_reason, Some(EndReason::MaxDuration));
    assert!(
        took >= Duration::from_secs(1) && took < Duration::from_millis(1500),
        "{took:?}"
    );
    assert_eq!(meta(&short_dir).end_reason, Some(EndReason::MaxDuration));
    assert_eq!(meta(&small_dir).end_reason, Some(EndReason::MaxSize));
    let limit_lines = c.lines.iter().filter(|l| l.kind == "record_limit").count();
    assert_eq!(limit_lines, 2);
    // Each recording keeps the lines sent while it ran: the long one saw both limits.
    c.stop(&long);
    let kept = orma_collectd::record::show::event_lines(&long_dir);
    assert_eq!(
        kept.iter().filter(|l| l.kind == "record_limit").count(),
        2,
        "{kept:?}"
    );
    let shown = c.request(ClientOp::RecordShow {
        record_id: None,
        dir: Some(long_dir.to_string_lossy().into()),
    });
    let Ok(ReplyBody::RecordShow { table }) = shown else {
        panic!("{shown:?}")
    };
    assert_eq!(table.event_lines, kept);
    assert!(
        orma_collectd::record::show::event_lines(&dir).is_empty(),
        "no file, no lines"
    );
    let lines = std::fs::read_to_string(small_dir.join("windows.jsonl")).unwrap();
    assert!(lines.lines().count() >= 2);
    for line in lines.lines() {
        let w: WindowLine = serde_json::from_str(line).unwrap();
        assert!(!w.snap.replay);
    }
}

#[test]
fn idle_ends_only_without_clients_and_recordings() {
    let dir = scratch("idle");
    let mut cfg = config(&dir);
    cfg.idle = Duration::from_millis(300);
    let mut server = Server::start(&dir, cfg);
    let mut c = server.client("orma");
    let (id, _) = c.start(RecordOptions {
        kind: Some(RecordKind::Windows),
        ..options(&dir)
    });
    drop(c);
    std::thread::sleep(Duration::from_millis(800));
    assert!(!server.finished(), "a recording keeps it");
    let mut c = server.client("orma");
    c.stop(&id);
    std::thread::sleep(Duration::from_millis(600));
    assert!(!server.finished(), "a client keeps it");
    drop(c);
    until(|| server.finished());
    assert_eq!(server.join(), Exit::Idle);
    assert!(!dir.join("run/collectd.sock").exists());
}

#[test]
fn a_second_instance_ends_at_once() {
    let dir = scratch("twice");
    let _first = Server::start(&dir, config(&dir));
    let stop = std::sync::atomic::AtomicBool::new(false);
    let second = orma_collectd::server::run(config(&dir), Box::new(Counting::default()), &stop);
    assert_eq!(second.unwrap(), Exit::Running);
}

#[test]
fn stop_signal_finalizes_with_collector_exit() {
    let dir = scratch("sigterm");
    let server = Server::start(&dir, config(&dir));
    let mut c = server.client("orma");
    let (_, rec) = c.start(options(&dir));
    assert_eq!(server.stop(), Exit::Signal);
    let m = meta(&rec);
    assert_eq!(m.state, RecordState::Finalized);
    assert_eq!(m.end_reason, Some(EndReason::CollectorExit));
    assert!(
        std::fs::read_to_string(dir.join("data/active"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn replay_and_export_read_windows() {
    let dir = scratch("replay");
    let server = Server::start(&dir, config(&dir));
    let mut c = server.client("orma");
    c.request(ClientOp::Configure(Configure {
        window_s: Some(0.05),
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
    let (id, rec) = c.start(RecordOptions {
        kind: Some(RecordKind::Windows),
        ..options(&dir)
    });
    recorded(&rec, 5);
    c.stop(&id);
    let frames = recorded(&rec, 5).len();

    let opened = c.request(ClientOp::ReplayOpen {
        dir: rec.display().to_string(),
    });
    let Ok(ReplyBody::ReplayOpened { replay_id }) = opened else {
        panic!("{opened:?}")
    };
    c.windows.clear();
    c.waiting_for = format!("{frames} replayed windows (lines of windows.jsonl)");
    let before = Instant::now();
    let mut replayed = 0;
    c.until(|m| {
        replayed += usize::from(matches!(m, ServerMessage::Window(_)));
        replayed == frames
    });
    assert!(c.windows.iter().all(|w| w.replay && w.hists.is_none()));
    assert!(before.elapsed() >= Duration::from_millis(150), "paced");
    let seqs: Vec<u64> = c.windows.iter().map(|w| w.seq).collect();
    assert!(seqs.windows(2).all(|p| p[0] < p[1]));

    c.request(ClientOp::ReplayPlay {
        replay_id: replay_id.clone(),
        rate: 4.0,
    })
    .unwrap();
    c.request(ClientOp::ReplayPause {
        replay_id: replay_id.clone(),
    })
    .unwrap();
    c.windows.clear();
    c.waiting_for = "the window the seek to frame 2 shows".into();
    c.request(ClientOp::ReplaySeek {
        replay_id: replay_id.clone(),
        frame: 2,
    })
    .unwrap();
    // The replay thread may send it before the server answers the seek.
    if c.windows.is_empty() {
        c.until(|m| matches!(m, ServerMessage::Window(_)));
    }
    assert_eq!(c.windows[0].seq, seqs[2]);
    assert!(
        c.request(ClientOp::ReplaySeek {
            replay_id: replay_id.clone(),
            frame: 10_000,
        })
        .is_err()
    );
    c.request(ClientOp::ReplayClose {
        replay_id: replay_id.clone(),
    })
    .unwrap();
    assert!(c.request(ClientOp::ReplayPause { replay_id }).is_err());

    let out = dir.join("run1.csv");
    c.request(ClientOp::Export {
        dir: rec.display().to_string(),
        out: out.display().to_string(),
        metrics: vec!["agent".into()],
    })
    .unwrap();
    let csv = std::fs::read_to_string(&out).unwrap();
    let mut rows = csv.lines();
    assert_eq!(
        rows.next(),
        Some("t_mono_ns,t_real_ns,metric,id,field,value")
    );
    assert!(rows.any(|r| r.contains(",agent,agent,collectd.rss_bytes,")));
    assert!(csv.contains(",agent,agent,ormad,\n"), "null is empty");
    assert!(dir.join("run1.meta.json").exists());
    let bad = c.request(ClientOp::Export {
        dir: rec.display().to_string(),
        out: out.display().to_string(),
        metrics: vec!["nonsense".into()],
    });
    assert!(bad.is_err());
}

#[test]
fn a_slow_client_is_dropped_not_waited_for() {
    let dir = scratch("slow");
    let server = Server::start(&dir, config(&dir));
    let mut slow = server.client("slow");
    slow.request(ClientOp::Subscribe {
        streams: vec![Stream::Window, Stream::EventLine],
    })
    .unwrap();
    let mut c = server.client("orma");
    c.request(ClientOp::Configure(Configure {
        window_s: Some(0.01),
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
    let (id, _) = c.start(RecordOptions {
        kind: Some(RecordKind::Windows),
        ..options(&dir)
    });
    // The drop comes after a number of frames, which instrumentation takes longer to send. An
    // empty write sends nothing and fails once the server has shut the connection down.
    let started = Instant::now();
    while matches!((&slow.stream).write(&[]), Ok(0)) {
        let windows = server.seen.0.lock().unwrap().windows;
        assert!(
            windows < 800,
            "the slow client, which read none of {windows} windows, is still connected"
        );
        assert!(
            started.elapsed() < Duration::from_secs(120),
            "{windows} windows in 120 s did not fill the slow client's queue"
        );
        c.recv();
    }
    c.stop(&id);
    let reading = Instant::now();
    let end = loop {
        assert!(
            reading.elapsed() < WAIT,
            "the slow client's stream did not end in {WAIT:?}"
        );
        match frame::read(&mut slow.stream) {
            Ok(Some(_)) => continue,
            end => break end,
        }
    };
    assert!(matches!(end, Ok(None)), "dropped, not timed out: {end:?}");
}

#[test]
fn out_of_range_values_are_refused_and_the_server_lives_on() {
    let dir = scratch("ranges");
    let server = Server::start(&dir, config(&dir));
    let mut c = server.client("orma");
    let window = |w| {
        ClientOp::Configure(Configure {
            window_s: Some(w),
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
        })
    };
    assert_eq!(
        c.request(window(1e300)).unwrap_err().code,
        code::BAD_REQUEST
    );
    for bad in [
        RecordOptions {
            cache_bytes: Some(1 << 60),
            ..options(&dir)
        },
        RecordOptions {
            split_duration_s: Some(u64::MAX),
            ..options(&dir)
        },
    ] {
        assert!(c.request(ClientOp::RecordStart(bad)).is_err());
    }

    c.request(window(0.05)).unwrap();
    let (id, rec) = c.start(RecordOptions {
        kind: Some(RecordKind::Windows),
        ..options(&dir)
    });
    let second = recorded(&rec, 2)[1].snap.seq;
    c.stop(&id);
    let opened = c.request(ClientOp::ReplayOpen {
        dir: rec.display().to_string(),
    });
    let Ok(ReplyBody::ReplayOpened { replay_id }) = opened else {
        panic!("{opened:?}")
    };
    c.request(ClientOp::ReplayPlay {
        replay_id: replay_id.clone(),
        rate: 1e-300,
    })
    .unwrap();
    std::thread::sleep(Duration::from_millis(100));
    c.windows.clear();
    c.request(ClientOp::ReplaySeek {
        replay_id,
        frame: 1,
    })
    .unwrap();
    // The window may come before the seek's ok, after the frame 0 that the play sent again.
    c.waiting_for = "the window the seek to frame 1 shows".into();
    if !c.windows.iter().any(|w| w.seq == second) {
        c.until(|m| matches!(m, ServerMessage::Window(w) if w.seq == second));
    }
    c.request(window(1.0)).unwrap();
}

fn configure_flows(chains: Vec<ChainSpec>, latest_nodes: Vec<String>) -> ClientOp {
    ClientOp::Configure(Configure {
        window_s: None,
        bandwidth: None,
        sched: None,
        malloc: None,
        pss: None,
        expected_hz: None,
        gpu: Some(true),
        dds: Some(true),
        rmw: None,
        loss: None,
        futex: Some(true),
        chains: Some(chains),
        latest_nodes: Some(latest_nodes),
    })
}

fn chain_of(name: &str, topics: &[&str]) -> ChainSpec {
    ChainSpec {
        name: name.into(),
        topics: topics
            .iter()
            .map(std::string::ToString::to_string)
            .collect(),
        mode: ChainMode::Lineage,
        deadline: None,
    }
}

#[test]
fn chains_and_latest_nodes_are_checked_and_reach_the_model() {
    let dir = scratch("chains");
    let server = Server::start(&dir, config(&dir));
    let mut c = server.client("orma");
    let one = configure_flows(vec![chain_of("short", &["/a"])], Vec::new());
    assert_eq!(c.request(one).unwrap_err().code, code::BAD_REQUEST);
    let regex = configure_flows(Vec::new(), vec!["(".into()]);
    assert_eq!(c.request(regex).unwrap_err().code, code::BAD_REQUEST);
    assert!(
        !c.state.as_ref().unwrap().monitor.gpu,
        "a refused configure changes nothing"
    );

    let perception = chain_of("perception", &["/camera", "/objects"]);
    let good = configure_flows(vec![perception.clone()], vec!["/fusion.*".into()]);
    c.request(good).unwrap();
    let s = c.state.clone().unwrap();
    assert!(s.monitor.gpu);
    assert!(s.monitor.dds && s.monitor.futex);
    assert_eq!(s.monitor.chains, std::slice::from_ref(&perception));
    assert_eq!(s.monitor.latest_nodes, ["/fusion.*"]);
    {
        let seen = server.seen.0.lock().unwrap();
        assert!(seen.gpu);
        assert_eq!(seen.chains, std::slice::from_ref(&perception));
        assert_eq!(seen.latest_nodes, ["^(?:/fusion.*)$"]);
    }

    let bad = RecordOptions {
        chains: Some(vec![chain_of("short", &["/a"])]),
        ..options(&dir)
    };
    assert_eq!(
        c.request(ClientOp::RecordStart(bad)).unwrap_err().code,
        code::BAD_REQUEST
    );
    let planning = chain_of("planning", &["/objects", "/trajectory"]);
    let (id, rec) = c.start(RecordOptions {
        kind: Some(RecordKind::Windows),
        chains: Some(vec![planning.clone(), perception.clone()]),
        latest_nodes: Some(vec!["/planner".into()]),
        ..options(&dir)
    });
    {
        let seen = server.seen.0.lock().unwrap();
        assert_eq!(seen.chains, [perception.clone(), planning.clone()]);
        assert_eq!(seen.latest_nodes, ["^(?:/fusion.*)$", "^(?:/planner)$"]);
    }
    let meta: RecordMeta =
        serde_json::from_slice(&std::fs::read(rec.join("meta.json")).unwrap()).unwrap();
    assert_eq!(
        meta.options.chains,
        Some(vec![planning, perception.clone()])
    );
    c.stop(&id);
    until(|| server.seen.0.lock().unwrap().chains.len() == 1);
}

/// A window whose chain has alarms on stage 1 only: one `chain_early_miss` line names it.
#[test]
fn early_alarms_in_a_window_become_event_lines() {
    let dir = scratch("early");
    let server = Server::start(&dir, config(&dir));
    let stage = |constraint_ns, alarms, worst_ns| EarlyStage {
        constraint_ns,
        alarms,
        worst_ns,
        overdue: 0,
        overdue_on_time: 0,
    };
    let overdue = EarlyStage {
        overdue: 3,
        overdue_on_time: 1,
        ..stage(20_000_000, 3, None)
    };
    server.seen.0.lock().unwrap().window_chains = vec![Chain {
        name: "plan".into(),
        mode: ChainMode::First,
        topics: vec!["/a".into(), "/b".into(), "/c".into(), "/d".into()],
        count: 4,
        e2e: None,
        steps: vec![None, None, None],
        broken: 0,
        early: Some(ChainEarly {
            deadline_ns: 30_000_000,
            misses: 2,
            stages: vec![
                stage(0, 0, None),
                stage(12_000_000, 2, Some(15_500_000)),
                overdue,
            ],
            unfinished: 0,
            unfinished_on_time: 0,
        }),
    }];
    let mut c = server.client("orma");
    c.request(ClientOp::Subscribe {
        streams: vec![Stream::Window, Stream::EventLine],
    })
    .unwrap();
    c.until(|m| matches!(m, ServerMessage::EventLine(l) if l.kind == "chain_early_miss"));
    let line = c
        .lines
        .iter()
        .find(|l| l.kind == "chain_early_miss")
        .unwrap();
    assert_eq!(line.level, Level::Warn);
    assert_eq!(
        line.text,
        "chain plan stage 1 (/b -> /c): 2 started more than 12000.0 us after the source, \
         the latest at 15500.0 us; deadline 30000.0 us"
    );
    c.until(|m| matches!(m, ServerMessage::EventLine(l) if l.text.contains("stage 2")));
    let line = c.lines.iter().find(|l| l.text.contains("stage 2")).unwrap();
    assert_eq!(
        line.text,
        "chain plan stage 2 (/c -> /d): 3 started more than 20000.0 us after the source, \
         3 overdue with no start by then, 1 overdue that started in time but were recorded late; \
         deadline 30000.0 us"
    );
    c.until(|m| matches!(m, ServerMessage::Window(_)));
    let lines = c
        .lines
        .iter()
        .filter(|l| l.kind == "chain_early_miss")
        .count();
    assert_eq!(
        lines,
        2 * c.windows.len(),
        "one line per window and stage, none for stage 0"
    );
}

#[test]
fn export_flattens_spans_chains_and_host() {
    let dir = scratch("export_new");
    let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../common/orma_proto/golden");
    std::fs::copy(golden.join("meta/meta.json"), dir.join("meta.json")).unwrap();
    let line: serde_json::Value =
        serde_json::from_slice(&std::fs::read(golden.join("window_line/line.json")).unwrap())
            .unwrap();
    std::fs::write(dir.join("windows.jsonl"), format!("{line}\n")).unwrap();
    let out = dir.join("out.csv");
    let metrics = ["spans", "chains", "host", "processes"].map(String::from);
    orma_collectd::record::export::export(&dir, &out, &metrics).unwrap();
    let csv = std::fs::read_to_string(&out).unwrap();
    let has = |row: &str| csv.lines().any(|l| l.ends_with(row));
    assert!(
        has(",spans,span:4021:771234:infer@7f10a0#c:4021:771234:ros:55a0c1d0#,hz,30.0"),
        "{csv}"
    );
    assert!(has(",chains,perception,steps.0.p99_ns,2097152"), "{csv}");
    assert!(has(",chains,perception,broken,2"), "{csv}");
    assert!(has(",host,cpu:2,mhz,"), "{csv}");
    assert!(has(",host,thermal:x86_pkg_temp,temp_c,40.0"), "{csv}");
    assert!(has(",host,throttle:package,count,0"), "{csv}");
    assert!(has(",host,net:enp5s0,rx_bps,2493.4"), "{csv}");
    assert!(has(",host,udp,rcvbuf_errors,0"), "{csv}");
    assert!(
        has(",host,gpu:0,name,NVIDIA GeForce RTX 4070 SUPER"),
        "{csv}"
    );
    assert!(has(",host,gpu:0,throttle,idle"), "{csv}");
    assert!(has(",host,memory,shmem_bytes,1342177280"), "{csv}");
    assert!(has(",host,shm,allocated_bytes,1335296"), "{csv}");
    assert!(has(",host,shm:fastdds,min_file_bytes,524512"), "{csv}");
    assert!(has(",rss_shmem_bytes,16777216"), "{csv}");
}

/// Every value a window records reaches the CSV: lists of values and of entries, the other
/// processes, the histograms, and the host's power, disks, engines and memory bus.
#[test]
fn export_reaches_every_recorded_value() {
    let dir = scratch("export_all");
    let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../common/orma_proto/golden");
    std::fs::copy(golden.join("meta/meta.json"), dir.join("meta.json")).unwrap();
    let mut line: serde_json::Value =
        serde_json::from_slice(&std::fs::read(golden.join("window_line/line.json")).unwrap())
            .unwrap();
    let snap = &mut line["snap"];
    let qos = serde_json::json!({
        "depth": 10, "history": "keep_last", "reliability": "reliable", "durability": "volatile"
    });
    snap["subscriptions"][0]["qos"] = serde_json::json!([qos]);
    let publisher = snap["topics"][0]["publishers"][0].clone();
    snap["topics"][0]["publisher_qos"] = serde_json::json!([{"publisher": publisher, "qos": qos}]);
    snap["topics"][0]["paths"] = serde_json::json!([{"path": "net", "takes": 5, "hop": null}]);
    snap["host"]["engines"] =
        serde_json::json!([{"name": "nvjpg", "clock_mhz": 600, "active_pct": 12.5}]);
    snap["host"]["memory_bus"] =
        serde_json::json!({"util_pct": 25.0, "clock_mhz": 3199, "gbps": 51.2});
    let topic = snap["topics"][0]["id"].as_str().unwrap().to_string();
    let publisher = publisher.as_str().unwrap().to_string();
    std::fs::write(dir.join("windows.jsonl"), format!("{line}\n")).unwrap();
    let out = dir.join("out.csv");
    orma_collectd::record::export::export(&dir, &out, &[]).unwrap();
    let csv = std::fs::read_to_string(&out).unwrap();
    let has = |row: &str| csv.lines().any(|l| l.ends_with(row));
    for row in [
        ",processes,p:4021:771234,fastdds_shm.own_bytes.0,552960".to_string(),
        ",processes,p:4021:771234,fastdds_shm.opened,3".into(),
        ",qos.0.reliability,reliable".into(),
        format!(",topics,{topic},publisher_qos.{publisher}.qos.depth,10"),
        format!(",topics,{topic},paths.net.takes,5"),
        ",threads,t:4021:771234:4025,cpus.0,2".into(),
        ",hists,c:4021:771234:ros:55a0c1d0,duration.20,7".into(),
        ",hists,c:4021:771234:ros:55a0c1d0,duration.21,3".into(),
        ",hists,c:4021:771234:ros:55a0c1d0,duration.scheme,log2".into(),
        ",other_processes,900,comm,chrome".into(),
        ",other_processes,900,rss_bytes,1073741824".into(),
        ",other_processes,rest,count,300".into(),
        ",other_processes,rest,cpu_pct,3.25".into(),
        ",other_processes,unattributed,cpu_pct,0.5".into(),
        ",host,power:ina3221:VDD_IN,watts,6.25".into(),
        ",host,power:rapl,missing,no window from ormad".into(),
        ",host,usage,cpu_pct,12.5".into(),
        ",host,cpu:0,busy_pct,5.0".into(),
        ",host,cpu:2,busy_pct,".into(),
        ",host,disk:sda,write_bps,20480.0".into(),
        ",host,engine:nvjpg,active_pct,12.5".into(),
        ",host,memory_bus,gbps,51.2".into(),
    ] {
        assert!(has(&row), "{row} not in\n{csv}");
    }
    // Zero buckets and lists of ids are not rows.
    assert!(!has(",duration.0,0"), "{csv}");
    assert!(!csv.contains(",publishers."), "{csv}");
}

/// The windows recording `rec` has written, once it has `n`. A window lasts as long as the host's
/// sampling, which instrumentation makes longer than the window.
fn recorded(rec: &Path, n: usize) -> Vec<WindowLine> {
    let started = Instant::now();
    loop {
        let text = std::fs::read_to_string(rec.join("windows.jsonl")).unwrap();
        // The last line may still be partly written.
        let lines: Vec<WindowLine> = text
            .split_inclusive('\n')
            .filter(|l| l.ends_with('\n'))
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        if lines.len() >= n {
            return lines;
        }
        assert!(
            started.elapsed() < WAIT,
            "{} of {n} windows in {} after {WAIT:?}",
            lines.len(),
            rec.display()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The bytes an unprivileged writer may still use on the file system of `path`.
fn free_bytes(path: &std::path::Path) -> u64 {
    let out = std::process::Command::new("df")
        .args(["--output=avail", "-B1"])
        .arg(path)
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    text.lines().nth(1).unwrap().trim().parse().unwrap()
}
