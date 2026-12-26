//! Helpers for `WP3a`'s tests: an in-process orma-collectd with a counting model, and a client.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::io;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use orma_collectd::record::Caps;
use orma_collectd::server::{self, Config, Exit, Model};
use orma_collectd::sources::ormad::Sel;
use orma_collectd::sys;
use orma_proto::Ingest;
use orma_proto::frame;
use orma_proto::msg::*;
use orma_proto::records::Record;
use regex::Regex;

pub const WAIT: Duration = Duration::from_secs(10);

/// A directory removed when dropped; declared before the server, it outlives it.
pub struct Scratch(PathBuf);

impl std::ops::Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn scratch(name: &str) -> Scratch {
    let dir = std::env::temp_dir().join(format!("orma_collectd_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Scratch(dir)
}

/// What the model saw.
#[derive(Default)]
pub struct Seen {
    pub records: Vec<(Method, u32, u16)>,
    pub aggregates: Vec<(Method, Aggregate)>,
    pub windows: u64,
    pub sched: bool,
    pub expected_hz: BTreeMap<String, f64>,
    /// What each window lists as its processes.
    pub processes: Vec<Process>,
    pub nodes: Vec<Node>,
    pub unowned: std::collections::BTreeSet<u32>,
    pub gpu: bool,
    pub pss: bool,
    pub loss: bool,
    /// Every process given to `add_broken`.
    pub broken: Sel,
    pub futex: Sel,
    pub chains: Vec<ChainSpec>,
    pub latest_nodes: Vec<String>,
    /// What each window lists as its chains.
    pub window_chains: Vec<Chain>,
    /// How often records were handled before their window closed.
    pub settled: u64,
    /// What the next `take_alarms` gives.
    pub alarms: Vec<ChainAlarm>,
}

/// An `Ingest` that only counts, the stand-in for `WP3b`'s model.
#[derive(Clone, Default)]
pub struct Counting(pub Arc<Mutex<Seen>>);

impl Ingest for Counting {
    fn record(&mut self, method: Method, record: &Record<'_>) {
        let mut seen = self.0.lock().unwrap();
        seen.records.push((method, record.pid, record.header.event));
    }
    fn aggregates(&mut self, method: Method, rows: &[Aggregate]) {
        let mut seen = self.0.lock().unwrap();
        seen.aggregates
            .extend(rows.iter().map(|r| (method, r.clone())));
    }
    fn window(&mut self, t_mono_ns: u64, t_real_ns: u64, window_ns: u64, _: bool) -> Window {
        let mut seen = self.0.lock().unwrap();
        seen.windows += 1;
        Window {
            processes: seen.processes.clone(),
            nodes: seen.nodes.clone(),
            chains: seen.window_chains.clone(),
            ..empty_window(t_mono_ns, t_real_ns, window_ns)
        }
    }
}

impl Model for Counting {
    fn set_sched(&mut self, pids: Sel) {
        self.0.lock().unwrap().sched = pids != Sel::None;
    }
    fn set_hot(&mut self, _: Sel) {}
    fn set_pss(&mut self, on: bool) {
        self.0.lock().unwrap().pss = on;
    }
    fn set_loss(&mut self, on: bool) {
        self.0.lock().unwrap().loss = on;
    }
    fn add_broken(&mut self, pids: Sel) {
        self.0.lock().unwrap().broken.add(pids);
    }
    fn unowned(&self) -> std::collections::BTreeSet<u32> {
        self.0.lock().unwrap().unowned.clone()
    }
    fn set_lttng_span(&mut self, _: u64) {}
    fn set_expected_hz(&mut self, by_id: BTreeMap<String, f64>) {
        self.0.lock().unwrap().expected_hz = by_id;
    }
    fn set_probes(&mut self, gpu: bool, futex: Sel) {
        let mut seen = self.0.lock().unwrap();
        (seen.gpu, seen.futex) = (gpu, futex);
    }
    fn set_flows(&mut self, chains: Vec<ChainSpec>, latest_nodes: Vec<Regex>) {
        let mut seen = self.0.lock().unwrap();
        seen.chains = chains;
        seen.latest_nodes = latest_nodes
            .iter()
            .map(|r| r.as_str().to_string())
            .collect();
    }
    fn settle(&mut self, _: u64, _: u64, _: u64) {
        self.0.lock().unwrap().settled += 1;
    }
    fn take_alarms(&mut self) -> Vec<ChainAlarm> {
        std::mem::take(&mut self.0.lock().unwrap().alarms)
    }
}

pub fn no_change() -> Configure {
    Configure {
        window_s: None,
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
    }
}

/// `/a` -> `/b` -> `/c`, by the first publish after the source's, due 20 ms after it; stage 1 is
/// to start within 5 ms.
pub fn due_chain() -> ChainSpec {
    ChainSpec {
        name: "plan".into(),
        topics: ["/a", "/b", "/c"].map(String::from).to_vec(),
        mode: ChainMode::First,
        deadline: Some(ChainDeadline {
            deadline_ns: 20_000_000,
            constraints_ns: vec![0, 5_000_000],
            overdue: false,
        }),
    }
}

pub fn empty_window(t_mono_ns: u64, t_real_ns: u64, window_ns: u64) -> Window {
    Window {
        seq: 0,
        replay: false,
        t_mono_ns,
        t_real_ns,
        window_ns,
        behind: false,
        processes: Vec::new(),
        threads: Vec::new(),
        nodes: Vec::new(),
        executors: Vec::new(),
        callbacks: Vec::new(),
        topics: Vec::new(),
        subscriptions: Vec::new(),
        flows: Vec::new(),
        spans: Vec::new(),
        chains: Vec::new(),
        host: None,
        other_processes: None,
        agent: Agent {
            ormad: None,
            collectd: ProcUse {
                cpu_pct: None,
                rss_bytes: None,
            },
            bpf: Vec::new(),
            maps: Vec::new(),
            shm: ShmUse {
                files: 0,
                bytes: 0,
                ring_drops: 0,
            },
            lttng_discarded: None,
            collect_ns: 0,
            probes_missing: Vec::new(),
        },
        hists: None,
    }
}

pub fn config(dir: &Path) -> Config {
    for d in ["shm", "data"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    Config {
        runtime_dir: dir.join("run"),
        data_dir: dir.join("data"),
        shm_dir: dir.join("shm"),
        ormad_socket: dir.join("ormad.sock"),
        caps: Caps::default(),
        idle: Duration::from_secs(300),
        disk: sys::disk,
        guard: None,
        lttng: false,
    }
}

pub struct Server {
    pub socket: PathBuf,
    pub dir: PathBuf,
    pub seen: Counting,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<io::Result<Exit>>>,
}

impl Server {
    pub fn start(dir: &Path, config: Config) -> Server {
        let seen = Counting::default();
        Server::with(dir, config, seen.clone(), seen)
    }

    /// A server on `model`, which `seen` need not watch.
    pub fn with(dir: &Path, config: Config, model: impl Model + 'static, seen: Counting) -> Server {
        let socket = config.socket();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let thread = thread::spawn(move || server::run(config, Box::new(model), &flag));
        until(|| socket.exists());
        Server {
            socket,
            dir: dir.to_path_buf(),
            seen,
            stop,
            thread: Some(thread),
        }
    }

    pub fn client(&self, name: &str) -> Client {
        Client::connect(&self.socket, name)
    }

    pub fn finished(&self) -> bool {
        self.thread
            .as_ref()
            .is_none_or(std::thread::JoinHandle::is_finished)
    }

    /// Stops as SIGTERM does.
    pub fn stop(mut self) -> Exit {
        self.stop.store(true, Ordering::Relaxed);
        self.join()
    }

    pub fn join(&mut self) -> Exit {
        self.thread.take().unwrap().join().unwrap().unwrap()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Each thread of this process (the servers run in it) twice, 200 ms apart: name, state, CPU
/// ticks used in between, the system call it is in and the kernel function it waits in. Read when
/// a server did not answer, to tell a busy one from a blocked one.
pub fn threads() -> String {
    // By tid: a new thread has its parent's name until it sets its own.
    fn sample() -> BTreeMap<String, (String, String, u64, String, String)> {
        let mut all = BTreeMap::new();
        for t in std::fs::read_dir("/proc/self/task")
            .into_iter()
            .flatten()
            .flatten()
        {
            let at = |f: &str| std::fs::read_to_string(t.path().join(f)).unwrap_or_default();
            let stat = at("stat");
            let rest: Vec<&str> = stat
                .rsplit_once(") ")
                .map_or("", |(_, r)| r)
                .split(' ')
                .collect();
            let ticks = |i: usize| rest.get(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            let state = rest.first().copied().unwrap_or("?").to_owned();
            let syscall = at("syscall")
                .split(' ')
                .next()
                .unwrap_or("?")
                .trim()
                .to_owned();
            let tid = t.file_name().to_string_lossy().into_owned();
            let name = at("comm").trim().to_owned();
            all.insert(
                tid,
                (name, state, ticks(11) + ticks(12), syscall, at("wchan")),
            );
        }
        all
    }
    let first = sample();
    thread::sleep(Duration::from_millis(200));
    let mut out = format!(
        "loadavg {}",
        std::fs::read_to_string("/proc/loadavg").unwrap_or_default()
    );
    for (tid, (name, state, ticks, syscall, wchan)) in sample() {
        let used = first.get(&tid).map_or_else(
            || "new".to_owned(),
            |f| (ticks - f.2.min(ticks)).to_string(),
        );
        out += &format!(
            "  {tid} {name}: {state}, {used} ticks in 200 ms, syscall {syscall}, waits in {wchan}\n"
        );
    }
    out
}

pub fn until(mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < WAIT, "timed out");
        thread::sleep(Duration::from_millis(10));
    }
}

pub struct Client {
    pub stream: UnixStream,
    next: u64,
    pub state: Option<State>,
    pub lines: Vec<EventLine>,
    pub windows: Vec<Window>,
    /// Said when no message comes: the last op sent, and what the test waits for.
    last_op: String,
    pub waiting_for: String,
}

impl Client {
    pub fn raw(socket: &Path) -> Client {
        let stream = UnixStream::connect(socket).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        Client {
            stream,
            next: 1,
            state: None,
            lines: Vec::new(),
            windows: Vec::new(),
            last_op: String::new(),
            waiting_for: String::new(),
        }
    }

    /// Connected, past hello and the first state.
    pub fn connect(socket: &Path, name: &str) -> Client {
        let mut c = Client::raw(socket);
        c.send(ClientOp::Hello(Hello {
            proto: PROTO,
            client: name.into(),
            pid: std::process::id(),
        }));
        assert!(matches!(c.recv(), ServerMessage::Hello(_)));
        assert!(matches!(c.recv(), ServerMessage::State(_)));
        c
    }

    pub fn send(&mut self, op: ClientOp) -> u64 {
        let id = self.next;
        self.next += 1;
        self.last_op = format!("{op:?}").chars().take(80).collect();
        frame::write_json(&mut self.stream, &ClientRequest { id, op }).unwrap();
        id
    }

    pub fn recv(&mut self) -> ServerMessage {
        let f = match frame::read(&mut self.stream) {
            Ok(f) => f.expect("a message"),
            Err(e) => panic!(
                "no message from the server ({e}) after {} (request {}), {} windows so far, \
                 waiting for {}; {}",
                self.last_op,
                self.next - 1,
                self.windows.len(),
                self.waiting_for,
                threads()
            ),
        };
        let m: ServerMessage = serde_json::from_slice(&f.payload).unwrap();
        match &m {
            ServerMessage::State(s) => self.state = Some(s.clone()),
            ServerMessage::EventLine(l) => self.lines.push(l.clone()),
            ServerMessage::Window(w) => self.windows.push((**w).clone()),
            _ => {}
        }
        m
    }

    /// Reads until `done` holds for a message, keeping state, lines and windows on the way.
    pub fn until(&mut self, mut done: impl FnMut(&ServerMessage) -> bool) -> ServerMessage {
        let start = Instant::now();
        loop {
            assert!(
                start.elapsed() < WAIT,
                "timed out waiting for a message: {}",
                self.waiting_for
            );
            let m = self.recv();
            if done(&m) {
                return m;
            }
        }
    }

    /// Reads until the server's state holds `done`, starting from the state already kept: what
    /// waits for a change can find it already in the state that came with hello.
    pub fn until_state(&mut self, mut done: impl FnMut(&State) -> bool) {
        if self.state.as_ref().is_some_and(&mut done) {
            return;
        }
        self.until(|m| matches!(m, ServerMessage::State(s) if done(s)));
    }

    /// The reply or error to request `id`.
    pub fn answer(&mut self, id: u64) -> Result<ReplyBody, ErrorMessage> {
        match self.until(|m| match m {
            ServerMessage::Reply(r) => r.id == id,
            ServerMessage::Error(e) => e.id == Some(id),
            _ => false,
        }) {
            ServerMessage::Reply(r) => Ok(r.body),
            ServerMessage::Error(e) => Err(e),
            _ => unreachable!(),
        }
    }

    pub fn request(&mut self, op: ClientOp) -> Result<ReplyBody, ErrorMessage> {
        let id = self.send(op);
        self.answer(id)
    }

    pub fn start(&mut self, options: RecordOptions) -> (String, PathBuf) {
        match self.request(ClientOp::RecordStart(options)) {
            Ok(ReplyBody::RecordStarted { record_id, dir }) => (record_id, PathBuf::from(dir)),
            other => panic!("record_start: {other:?}"),
        }
    }

    pub fn stop(&mut self, record_id: &str) {
        let r = self.request(ClientOp::RecordStop {
            record_id: record_id.into(),
        });
        assert!(matches!(r, Ok(ReplyBody::Empty {})), "{r:?}");
    }

    pub fn recording(&self, id: &str) -> Option<Recording> {
        self.state
            .as_ref()?
            .recordings
            .iter()
            .find(|r| r.id == id)
            .cloned()
    }

    /// Reads states until recording `id` has ended.
    pub fn ended(&mut self, id: &str) -> Recording {
        self.waiting_for = format!("recording {id} to end");
        self.until_state(|s| {
            s.recordings
                .iter()
                .any(|r| r.id == id && r.state != RecordState::Recording)
        });
        self.recording(id).unwrap()
    }
}

pub fn options(dir: &Path) -> RecordOptions {
    RecordOptions {
        dir: Some(dir.display().to_string()),
        ..RecordOptions::default()
    }
}

pub fn meta(dir: &Path) -> RecordMeta {
    orma_collectd::record::show::read_meta(dir).unwrap()
}

pub fn own_starttime() -> u64 {
    sys::starttime(std::process::id()).unwrap()
}
