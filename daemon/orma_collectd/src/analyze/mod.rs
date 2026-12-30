//! `orma analyze <dir>`: runs a recording's event files through the offline
//! model window by window and writes the intervals per message, per callback and per DDS write,
//! and the chain steps, as CSV, with exact summaries (p50, p90, p99, max; the CSV also p99.9). The tail
//! samples get the host's state from the recording's windows (design 20.12).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use orma_common::events::{ORMA_EVFILE_MAGIC, orma_evfile_header};
use orma_common::read;
use orma_common::shm::ORMA_SHM_VERSION;
use orma_proto::Ingest;
use orma_proto::msg::{
    Callback, CallbackKind, ChainMode, ChainSpec, DeliveryPath, FlowKind, HostWindow, Method,
    RecordMeta, RecordMethod, Window, WindowLine,
};
use orma_proto::records;
use regex::Regex;
use serde_json::{Value, json};

use crate::model::{Model, Sample, chain};
use crate::sources::ormad::Sel;

mod summary;

/// Windows run after the last record, so pending pairs and callbacks resolve.
const DRAIN_WINDOWS: u64 = 3;
/// Samples per entity in `tails.csv`: the largest, down to its p99.
const TAIL_ROWS: usize = 10;

fn path_name(p: DeliveryPath) -> &'static str {
    match p {
        DeliveryPath::Broker => "broker",
        DeliveryPath::Loan => "loan",
        DeliveryPath::Shm => "shm",
        DeliveryPath::Net => "net",
        DeliveryPath::Unknown => "unknown",
    }
}

/// Nearest-rank quantile of sorted values.
pub fn quantile(sorted: &[u64], q: f64) -> u64 {
    let rank = ((q * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len());
    sorted[rank - 1]
}

/// When a sample happened, and on which thread when it has one.
type When = (u64, Option<u32>);
type At = Option<When>;
type Lat = BTreeMap<String, Vec<(u64, At)>>;

/// A subscription over the windows it was in: a window without a value adds nothing and is not
/// counted as measured.
#[derive(Default)]
struct SubTakes {
    /// The topic's id.
    topic: String,
    taken: u64,
    lost: Option<u64>,
    /// Windows with a loss count.
    lost_measured: u32,
    measured: u32,
    present: u32,
}

/// A node's CPU over the windows it had a value in, which is its CPU % base: time before it
/// started, after it ended, or without a value is not in its mean.
#[derive(Default)]
struct NodeCpu {
    fqn: String,
    cpu_ns: f64,
    measured_ns: u64,
    sched: bool,
}

#[derive(Default)]
struct Tables {
    /// Table title, then entity id, then values in ns.
    lat: BTreeMap<&'static str, Lat>,
    sub_takes: BTreeMap<String, SubTakes>,
    topic_ambiguous: BTreeMap<String, u64>,
    topic_drops: BTreeMap<String, (u64, u64)>,
    flows: BTreeMap<String, (u64, u64)>,
    blind: BTreeMap<String, u64>,
    node_cpu: BTreeMap<String, NodeCpu>,
    /// Per chain: instances that reached the end, and publishes that did not reach the source.
    chains: BTreeMap<String, (u64, u64)>,
    /// Per chain: publishes of its first topic.
    sources: BTreeMap<String, u64>,
    duration_ns: u64,
    /// Callback id to `callback_name`.
    names: BTreeMap<String, String>,
    /// Node id, and callback id, to the node's name.
    node_of: BTreeMap<String, String>,
    /// The entity id of a chain step to its chain, step and topic id.
    steps: BTreeMap<String, (String, usize, String)>,
    /// Per chain step and source publish: the first publish made from it.
    first: BTreeMap<(String, u64), u64>,
}

const HOP: &str = "transport hop (publish -> take)";
const WAKE: &str = "wake latency (publish -> wake)";
const DISPATCH: &str = "dispatch wait (wake -> callback start)";
const CALLBACK: &str = "callback duration";
const ONCPU: &str = "callback on-CPU";
const WAIT: &str = "executor wait (wait -> wake)";
const CPU_WAIT: &str = "CPU wait (wakeup -> on CPU)";
const DWELL: &str = "flow dwell (take -> publish)";
const SPAN: &str = "span duration";
const CHAIN: &str = "chain step (source publish -> publish on the step's topic)";
const CHAIN_FIRST: &str =
    "chain first output (source publish -> first publish made from it on the step's topic)";
const CUDA: &str = "callback CUDA driver calls";
const CUDA_SYNC: &str = "callback CUDA synchronize";
const FUTEX: &str = "callback futex wait";
const PRE_DDS: &str = "publish -> DDS write start";
const DDS: &str = "DDS write";
const RMW_PUBLISH: &str = "rmw_publish call";
const RMW_TAKE: &str = "rmw_take_with_info call (taken)";
const PATH_HOP: &str = "transport hop by delivery path";
const DELIVER: &str = "take -> callback start";
const PY_CONVERT: &str = "rclpy take -> converted";
const HOLD: &str = "message hold (take -> release, borrow -> publish)";
const TABLES: [&str; 22] = [
    HOP,
    PATH_HOP,
    WAKE,
    DELIVER,
    PY_CONVERT,
    DISPATCH,
    CALLBACK,
    ONCPU,
    CUDA,
    CUDA_SYNC,
    FUTEX,
    WAIT,
    CPU_WAIT,
    PRE_DDS,
    DDS,
    RMW_PUBLISH,
    RMW_TAKE,
    HOLD,
    DWELL,
    SPAN,
    CHAIN,
    CHAIN_FIRST,
];

/// The parts of the output, as `--only` names them.
pub const SECTIONS: [&str; 8] = [
    "transport",
    "callbacks",
    "executors",
    "subscriptions",
    "flows",
    "spans",
    "chains",
    "nodes",
];

fn section(table: &str) -> &'static str {
    match table {
        DISPATCH | CALLBACK | ONCPU | CUDA | CUDA_SYNC | FUTEX => "callbacks",
        WAIT | CPU_WAIT => "executors",
        DWELL => "flows",
        SPAN => "spans",
        CHAIN | CHAIN_FIRST => "chains",
        _ => "transport",
    }
}

/// What the output shows; the CSV files hold everything.
#[derive(Default)]
pub struct View {
    pub json: bool,
    /// The chains, the slowest callbacks, the losses and what the numbers rest on, and no more.
    pub summary: bool,
    /// Of `SECTIONS`; all when empty.
    pub only: Vec<String>,
    /// Of the rows that belong to a node, those of the nodes it matches.
    pub node: Option<Regex>,
    /// As `orma record --latest-node`, in place of the recording's own when not empty.
    pub latest_nodes: Vec<String>,
}

impl View {
    pub fn set_only(&mut self, list: &str) -> Result<(), String> {
        for name in list.split(',') {
            if !SECTIONS.contains(&name) {
                return Err(format!(
                    "--only {name:?}: not one of {}",
                    SECTIONS.join(", ")
                ));
            }
            self.only.push(name.into());
        }
        Ok(())
    }

    /// `re` matches whole node names, as in `orma record --node`.
    pub fn set_node(&mut self, re: &str) -> Result<(), String> {
        let whole = Regex::new(&format!("^(?:{re})$"));
        self.node = Some(whole.map_err(|e| format!("--node {re:?}: {e}"))?);
        Ok(())
    }

    fn section(&self, name: &str) -> bool {
        self.only.is_empty() || self.only.iter().any(|o| o == name)
    }

    /// Topics and chains belong to no node and stay; an executor or a thread does not.
    fn row(&self, t: &Tables, id: &str) -> bool {
        let Some(re) = &self.node else { return true };
        match t.node(id) {
            Some(node) => re.is_match(node),
            None => id.starts_with("topic:") || t.is_chain(id),
        }
    }

    fn latency(&self, t: &Tables, table: &str, id: &str) -> bool {
        self.section(section(table)) && self.row(t, id)
    }
}

/// The name in a topic's id: `topic:ros:/name`, `topic:flux:/name:<key>`.
fn topic_name(id: &str) -> &str {
    id.split(':').nth(2).unwrap_or(id)
}

/// `/node sub /topic`, `/node service /name`, or the kind and the function of another callback.
fn callback_name(c: &Callback, nodes: &BTreeMap<&str, &str>) -> String {
    let kind = match c.kind {
        CallbackKind::Sub => "sub",
        CallbackKind::Timer => "timer",
        CallbackKind::Service => "service",
        CallbackKind::Flux => "flux",
        CallbackKind::Unknown => "callback",
    };
    let topic = c.topic.as_deref().map(topic_name);
    let node = c.node.as_deref().and_then(|n| nodes.get(n).copied());
    [
        node,
        Some(kind),
        topic.or(c.service.as_deref()).or(c.symbol.as_deref()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ")
}

impl Tables {
    fn add(&mut self, table: &'static str, id: &str, ns: u64, at: At) {
        self.lat
            .entry(table)
            .or_default()
            .entry(id.to_string())
            .or_default()
            .push((ns, at));
    }

    /// The names from the recording's windows: orma-collectd read them while the processes lived.
    fn name_callbacks(&mut self, lines: &[WindowLine]) {
        for l in lines {
            let nodes = l.snap.nodes.iter();
            let nodes: BTreeMap<&str, &str> =
                nodes.map(|n| (n.id.as_str(), n.fqn.as_str())).collect();
            for (id, fqn) in &nodes {
                self.node_of.insert((*id).into(), (*fqn).into());
            }
            for c in &l.snap.callbacks {
                self.names.insert(c.id.clone(), callback_name(c, &nodes));
                if let Some(fqn) = c.node.as_deref().and_then(|n| nodes.get(n)) {
                    self.node_of.insert(c.id.clone(), (*fqn).into());
                }
            }
        }
    }

    /// The node an id names: a node or callback id is the id or one of its `#` parts, and a node
    /// id also ends a part, as in `f:latest:n:<pid>:<starttime>:<address>#...`.
    fn node(&self, id: &str) -> Option<&str> {
        id.split('#').find_map(|part| {
            let ends = part.match_indices("n:").map(|(i, _)| &part[i..]);
            let node = std::iter::once(part)
                .chain(ends)
                .find_map(|k| self.node_of.get(k));
            node.map(String::as_str)
        })
    }

    fn is_chain(&self, id: &str) -> bool {
        self.lat
            .get(CHAIN)
            .is_some_and(|rows| rows.contains_key(id))
    }

    /// `id` after its name, when it has one.
    fn label(&self, id: &str) -> String {
        match self.names.get(id) {
            Some(name) => format!("{name}  {id}"),
            None => id.into(),
        }
    }

    /// Fills `CHAIN_FIRST` with the steps where a source has several outputs; elsewhere it would
    /// repeat `CHAIN`.
    fn first_outputs(&mut self) {
        let mut steps: BTreeMap<String, Vec<(u64, At)>> = BTreeMap::new();
        for ((step, t_source), ns) in std::mem::take(&mut self.first) {
            let at = Some((t_source + ns, None));
            steps.entry(step).or_default().push((ns, at));
        }
        if let Some(all) = self.lat.get(CHAIN) {
            steps.retain(|step, v| v.len() < all[step].len());
        }
        if !steps.is_empty() {
            self.lat.insert(CHAIN_FIRST, steps);
        }
    }

    fn window(&mut self, w: &Window) {
        self.duration_ns += w.window_ns;
        for s in &w.subscriptions {
            let e = self.sub_takes.entry(s.id.clone()).or_default();
            e.topic.clone_from(&s.topic);
            e.present += 1;
            if let Some(hz) = s.recv_hz {
                e.taken += (hz * w.window_ns as f64 / 1e9).round() as u64;
                e.measured += 1;
            }
            if let Some(l) = s.lost {
                *e.lost.get_or_insert(0) += l;
                e.lost_measured += 1;
            }
        }
        for t in &w.topics {
            if let Some(a) = t.drops.ambiguous {
                *self.topic_ambiguous.entry(t.id.clone()).or_default() += a;
            }
            if t.drops.publish.is_some() || t.drops.record.is_some() {
                let e = self.topic_drops.entry(t.id.clone()).or_default();
                e.0 += t.drops.publish.unwrap_or(0);
                e.1 += t.drops.record.unwrap_or(0);
            }
        }
        for f in &w.flows {
            if f.kind == FlowKind::Blind {
                *self.blind.entry(f.id.clone()).or_default() += f.count;
            } else {
                let e = self.flows.entry(f.id.clone()).or_default();
                e.0 += f.count;
                e.1 += f.ambiguous;
            }
        }
        for c in &w.chains {
            let e = self.chains.entry(c.name.clone()).or_default();
            e.0 += c.count;
            e.1 += c.broken;
        }
        for n in &w.nodes {
            let e = self.node_cpu.entry(n.id.clone()).or_default();
            e.fqn.clone_from(&n.fqn);
            if let Some(pct) = n.cpu_pct {
                e.cpu_ns += pct * w.window_ns as f64 / 100.0;
                e.measured_ns += w.window_ns;
            }
            e.sched = matches!(n.cpu_source, orma_proto::msg::CpuSource::Sched);
        }
    }
}

fn us(ns: u64) -> String {
    format!("{:.1}", ns as f64 / 1000.0)
}

/// A symbol may hold a comma.
fn csv_text(s: &str) -> String {
    if s.contains([',', '"']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.into()
    }
}

fn csv_opt(v: Option<u64>) -> String {
    v.map(|v| v.to_string()).unwrap_or_default()
}

/// The recording's event files in order, each checked and without its 16-byte header.
fn event_files(dir: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
    let events = dir.join("events");
    // An LTTng recording and a windows recording have none.
    if !events.is_dir() {
        return Ok(Vec::new());
    }
    let mut names: Vec<String> = fs::read_dir(&events)
        .map_err(|e| format!("{}: {e}", events.display()))?
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.ends_with(".ormaev") || n.ends_with(".ormaev.zst"))
        .collect();
    names.sort();
    names
        .into_iter()
        .map(|name| {
            let path = events.join(&name);
            let raw = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let bytes = if name.ends_with(".zst") {
                zstd::decode_all(raw.as_slice()).map_err(|e| format!("{name}: {e}"))?
            } else {
                raw
            };
            let header: orma_evfile_header =
                read(&bytes).ok_or_else(|| format!("{name}: shorter than its header"))?;
            if header.magic != ORMA_EVFILE_MAGIC || header.version != ORMA_SHM_VERSION {
                return Err(format!(
                    "{name}: not an orma event file of version {ORMA_SHM_VERSION}"
                ));
            }
            Ok((name, bytes[size_of::<orma_evfile_header>()..].to_vec()))
        })
        .collect()
}

/// `NAME=t1,t2,...[:first]`, the `--chain` of `orma-analyze` and `orma analyze`.
pub fn parse_chain(spec: &str) -> Result<ChainSpec, String> {
    let (name, rest) = spec
        .split_once('=')
        .ok_or_else(|| format!("--chain {spec:?}: not NAME=t1,t2,...[:first]"))?;
    let (topics, mode) = match rest.strip_suffix(":first") {
        Some(t) => (t, ChainMode::First),
        None => (rest, ChainMode::Lineage),
    };
    let c = ChainSpec {
        name: name.into(),
        topics: topics.split(',').map(str::to_string).collect(),
        mode,
        deadline: None,
    };
    chain::check(std::slice::from_ref(&c))?;
    Ok(c)
}

/// `dir`, or the one recording under it: `orma record -o DIR` creates each recording in a new
/// directory under DIR.
pub fn recording_dir(dir: &Path) -> Result<PathBuf, String> {
    if dir.join("meta.json").is_file() {
        return Ok(dir.into());
    }
    let mut under: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.join("meta.json").is_file())
        .collect();
    under.sort();
    match &under[..] {
        [] => Err(format!("{}: no recording in this directory", dir.display())),
        [one] => Ok(one.clone()),
        _ => {
            let list: String = under
                .iter()
                .map(|p| format!("\n  {}", p.display()))
                .collect();
            Err(format!(
                "{}: give one of its recordings:{list}",
                dir.display()
            ))
        }
    }
}

pub struct Report {
    pub text: String,
    pub records: u64,
    pub windows: u64,
}

/// Analyzes the recording in `dir` and writes `dir/analysis/{deliveries,callbacks,summary}.csv`,
/// and `chains.csv` for `chains`, or for the recording's own chains when that is empty.
pub fn run(dir: &Path, chains: Vec<ChainSpec>, view: &View) -> Result<Report, String> {
    let meta: RecordMeta = serde_json::from_slice(
        &fs::read(dir.join("meta.json")).map_err(|e| format!("meta.json: {e}"))?,
    )
    .map_err(|e| format!("meta.json: {e}"))?;
    let mut files = event_files(dir)?;
    let ctf = dir.join(crate::record::CTF);
    if files.is_empty() && ctf.is_dir() {
        let trace = crate::sources::lttng::ctf::read_trace(
            &ctf,
            &std::sync::atomic::AtomicBool::new(false),
        )
        .map_err(|e| format!("{}: {e}", ctf.display()))?;
        files.push((crate::record::CTF.into(), trace.records));
    }
    if files.is_empty() {
        return Err("the recording has no event files (a windows-only recording)".into());
    }
    let lines: Vec<WindowLine> = fs::read_to_string(dir.join("windows.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let window_ns = lines
        .first()
        .ok_or("windows.jsonl has no window, so the window length is unknown")?
        .snap
        .window_ns
        .max(1);
    let offset = meta.started.real_ns as i64 - meta.started.mono_ns as i64;
    let methods: BTreeMap<u32, Method> = meta
        .methods_by_pid
        .iter()
        .filter_map(|(p, m)| Some((p.parse().ok()?, *m)))
        .collect();
    let every_pid_uprobe = meta.options.method == Some(RecordMethod::Uprobe);

    let o = &meta.options;
    let chains = if chains.is_empty() {
        o.chains.clone().unwrap_or_default()
    } else {
        chains
    };
    chain::check(&chains)?;
    let latest = if view.latest_nodes.is_empty() {
        o.latest_nodes.as_deref().unwrap_or_default()
    } else {
        &view.latest_nodes
    };
    let latest = chain::latest_nodes(latest)?;
    // The recording's own may name nodes that never came; one typed now is a mistake.
    for (re, given) in latest.iter().zip(&view.latest_nodes) {
        let mut nodes = lines.iter().flat_map(|l| &l.snap.nodes);
        if !nodes.any(|n| re.is_match(&n.fqn)) {
            return Err(format!(
                "--latest-node {given:?} matches no whole node name in the recording"
            ));
        }
    }
    let mut model = Model::offline();
    // The ids of the events carry it, as those of the windows do.
    for p in lines.iter().flat_map(|l| &l.snap.processes) {
        let starttime = p.id.rsplit(':').next().and_then(|s| s.parse().ok());
        model.set_starttime(
            p.pid,
            starttime.ok_or_else(|| format!("process id {:?}", p.id))?,
        );
    }
    let futex = if o.futex == Some(true) {
        Sel::All
    } else {
        Sel::None
    };
    model.set_probes(o.gpu == Some(true), futex);
    let has_chains = !chains.is_empty();
    model.set_flows(chains.clone(), latest);
    let out = dir.join("analysis");
    fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut deliveries = String::from(
        "topic,subscription,pub_pid,sub_pid,sub_tid,t_pub_ns,t_take_ns,hop_ns,wake_ns,dispatch_ns,callback,callback_ns,path,deliver_ns,py_convert_ns\n",
    );
    let mut callbacks = String::from(
        "callback,node,tid,t_start_ns,duration_ns,oncpu_ns,dispatch_ns,cuda_ns,cuda_sync_ns,futex_ns,name\n",
    );
    let mut publishes = String::from("topic,pid,tid,t_write_end_ns,pub_to_dds_ns,dds_write_ns\n");
    let mut rmw_calls = String::from("topic,subscription,pid,tid,t_end_ns,call,duration_ns\n");
    let mut chain_rows = String::from("chain,mode,step,topic,t_source_ns,latency_ns\n");
    let mut tables = Tables::default();
    tables.name_callbacks(&lines);
    let mut windows = 0;
    let mut records = 0;
    let mut end: Option<u64> = None;

    let mut close = |model: &mut Model, t_end: u64, tables: &mut Tables| {
        let real = t_end.checked_add_signed(offset).unwrap_or(0);
        let w = model.window(t_end, real, window_ns, false);
        tables.window(&w);
        for s in model.take_samples() {
            match s {
                Sample::Delivery(d) => {
                    let at = Some((d.t_take_ns, Some(d.sub_tid)));
                    if let Some(h) = d.hop_ns {
                        tables.add(HOP, &d.topic, h, at);
                    }
                    if let Some(v) = d.wake_ns {
                        tables.add(WAKE, &d.subscription, v, at);
                    }
                    let path = d.path.map(path_name).unwrap_or_default();
                    if let Some(h) = d.hop_ns.filter(|_| !path.is_empty()) {
                        tables.add(PATH_HOP, &format!("{} {path}", d.topic), h, at);
                    }
                    if let Some(v) = d.deliver_ns {
                        tables.add(DELIVER, &d.subscription, v, at);
                    }
                    if let Some(v) = d.py_convert_ns {
                        tables.add(PY_CONVERT, &d.subscription, v, at);
                    }
                    let _ = writeln!(
                        deliveries,
                        "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
                        d.topic,
                        d.subscription,
                        d.pub_pid.map(|p| p.to_string()).unwrap_or_default(),
                        d.sub_pid,
                        d.sub_tid,
                        csv_opt(d.t_pub_ns),
                        d.t_take_ns,
                        csv_opt(d.hop_ns),
                        csv_opt(d.wake_ns),
                        csv_opt(d.dispatch_ns),
                        d.callback.unwrap_or_default(),
                        csv_opt(d.callback_ns),
                        path,
                        csv_opt(d.deliver_ns),
                        csv_opt(d.py_convert_ns),
                    );
                }
                Sample::Callback {
                    id,
                    node,
                    tid,
                    t_ns,
                    duration_ns,
                    oncpu_ns,
                    dispatch_ns,
                    cuda_ns,
                    cuda_sync_ns,
                    futex_ns,
                } => {
                    let at = Some((t_ns, Some(tid)));
                    tables.add(CALLBACK, &id, duration_ns, at);
                    for (table, v) in [
                        (ONCPU, oncpu_ns),
                        (DISPATCH, dispatch_ns),
                        (CUDA, cuda_ns),
                        (CUDA_SYNC, cuda_sync_ns),
                        (FUTEX, futex_ns),
                    ] {
                        if let Some(v) = v {
                            tables.add(table, &id, v, at);
                        }
                    }
                    let _ = writeln!(
                        callbacks,
                        "{id},{},{tid},{t_ns},{duration_ns},{},{},{},{},{},{}",
                        node.unwrap_or_default(),
                        csv_opt(oncpu_ns),
                        csv_opt(dispatch_ns),
                        csv_opt(cuda_ns),
                        csv_opt(cuda_sync_ns),
                        csv_opt(futex_ns),
                        tables
                            .names
                            .get(&id)
                            .map(|n| csv_text(n))
                            .unwrap_or_default(),
                    );
                }
                Sample::Publish {
                    topic,
                    pid,
                    tid,
                    t_ns,
                    pub_to_dds_ns,
                    dds_write_ns,
                } => {
                    let at = Some((t_ns, Some(tid)));
                    tables.add(DDS, &topic, dds_write_ns, at);
                    if let Some(v) = pub_to_dds_ns {
                        tables.add(PRE_DDS, &topic, v, at);
                    }
                    let _ = writeln!(
                        publishes,
                        "{topic},{pid},{tid},{t_ns},{},{dds_write_ns}",
                        csv_opt(pub_to_dds_ns)
                    );
                }
                Sample::RmwCall {
                    topic,
                    subscription,
                    pid,
                    tid,
                    t_ns,
                    ns,
                } => {
                    let at = Some((t_ns, Some(tid)));
                    let call = if let Some(s) = &subscription {
                        tables.add(RMW_TAKE, s, ns, at);
                        "take"
                    } else {
                        tables.add(RMW_PUBLISH, &topic, ns, at);
                        "publish"
                    };
                    let _ = writeln!(
                        rmw_calls,
                        "{topic},{},{pid},{tid},{t_ns},{call},{ns}",
                        subscription.unwrap_or_default()
                    );
                }
                Sample::Wait { executor, ns } => tables.add(WAIT, &executor, ns, None),
                Sample::CpuWait { thread, ns } => tables.add(CPU_WAIT, &thread, ns, None),
                Sample::Flow { id, dwell_ns } => tables.add(DWELL, &id, dwell_ns, None),
                Sample::Span { id, duration_ns } => tables.add(SPAN, &id, duration_ns, None),
                Sample::Hold {
                    topic,
                    subscription,
                    ns,
                } => tables.add(HOLD, &subscription.unwrap_or(topic), ns, None),
                Sample::Chain {
                    name,
                    mode,
                    step,
                    topic,
                    t_source_ns,
                    latency_ns,
                } => {
                    // Step 0 is the source's publish: a row so an instance that went no further
                    // shows, but no latency.
                    if step == 0 {
                        *tables.sources.entry(name.clone()).or_default() += 1;
                    } else {
                        let at = Some((t_source_ns + latency_ns, None));
                        let id = format!("{name}:{step}:{topic}");
                        tables.add(CHAIN, &id, latency_ns, at);
                        tables
                            .steps
                            .entry(id.clone())
                            .or_insert_with(|| (name.clone(), step, topic.clone()));
                        let first = tables.first.entry((id, t_source_ns)).or_insert(latency_ns);
                        *first = latency_ns.min(*first);
                    }
                    let mode = match mode {
                        ChainMode::Lineage => "lineage",
                        ChainMode::First => "first",
                    };
                    let _ = writeln!(
                        chain_rows,
                        "{name},{mode},{step},{topic},{t_source_ns},{latency_ns}"
                    );
                }
            }
        }
    };

    for (name, bytes) in &files {
        for r in records::positioned(bytes) {
            let r = r.map_err(|e| format!("{name}: {e}"))?;
            let t = r.header.t_mono_ns;
            let e = *end.get_or_insert(t - t % window_ns + window_ns);
            let mut e = e;
            while t >= e + window_ns {
                close(&mut model, e, &mut tables);
                windows += 1;
                e += window_ns;
            }
            end = Some(e);
            // A uprobe recording of every process names no pids.
            let method = match methods.get(&r.pid) {
                Some(m) => *m,
                None if every_pid_uprobe => Method::Uprobe,
                None => return Err(format!("{name}: pid {} has no method in meta.json", r.pid)),
            };
            model.record(method, &r);
            records += 1;
        }
    }
    let mut e = end.ok_or(
        "the recording has no events: no process was observed (orma record show says what was \
         missing)",
    )?;
    for _ in 0..DRAIN_WINDOWS {
        close(&mut model, e, &mut tables);
        windows += 1;
        e += window_ns;
    }
    // The drain windows had no records in them.
    tables.duration_ns -= (DRAIN_WINDOWS - 1) * window_ns;

    tables.first_outputs();
    if let Some(re) = &view.node
        && !tables.node_of.values().any(|n| re.is_match(n))
    {
        return Err(format!(
            "--node {:?}: the recording has no such node",
            re.as_str()
        ));
    }
    let rows = tables.rows();
    write_summary(&out, &tables, &rows)?;
    let mut text = String::new();
    if view.json || view.summary {
        let mut v = if view.summary {
            summary::build(&meta, &lines, &chains, &tables, &rows, view)
        } else {
            render_json(&tables, &rows, view)
        };
        v["recording"] = json!(dir);
        v["records"] = json!(records);
        v["windows"] = json!(windows);
        if view.json {
            let _ = writeln!(text, "{v}");
        } else {
            text = summary::render(&v);
        }
    } else {
        text = render(&tables, &rows, view);
    }
    let hosts = Hosts::new(&lines);
    if !hosts.0.is_empty() {
        let (tails, context) = tails(&tables, &hosts, view);
        write(&out.join("tails.csv"), &tails)?;
        if !view.json && !view.summary {
            text.push_str(&context);
        }
    }
    write(&out.join("deliveries.csv"), &deliveries)?;
    write(&out.join("callbacks.csv"), &callbacks)?;
    if publishes.lines().count() > 1 {
        write(&out.join("publishes.csv"), &publishes)?;
    }
    if rmw_calls.lines().count() > 1 {
        write(&out.join("rmw_calls.csv"), &rmw_calls)?;
    }
    if has_chains {
        write(&out.join("chains.csv"), &chain_rows)?;
    }
    Ok(Report {
        text,
        records,
        windows,
    })
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

/// The exact quantiles of one entity in one latency table.
struct Row<'a> {
    table: &'static str,
    id: &'a str,
    n: usize,
    /// p50, p90, p99, p99.9 and max, ns.
    q: [u64; 5],
}

impl Tables {
    /// Every latency table, each by falling p99.
    fn rows(&self) -> Vec<Row<'_>> {
        let mut all = Vec::new();
        for table in TABLES {
            let Some(entities) = self.lat.get(table) else {
                continue;
            };
            let mut rows: Vec<Row> = entities
                .iter()
                .map(|(id, v)| {
                    let mut v: Vec<u64> = v.iter().map(|s| s.0).collect();
                    v.sort_unstable();
                    let q = [0.5, 0.9, 0.99, 0.999, 1.0].map(|q| quantile(&v, q));
                    Row {
                        table,
                        id,
                        n: v.len(),
                        q,
                    }
                })
                .collect();
            rows.sort_by_key(|r| std::cmp::Reverse(r.q[2]));
            all.append(&mut rows);
        }
        all
    }
}

fn write_summary(out: &Path, t: &Tables, rows: &[Row]) -> Result<(), String> {
    let mut s = String::from("table,entity,n,p50_ns,p90_ns,p99_ns,p999_ns,max_ns,name\n");
    for r in rows {
        let [p50, p90, p99, p999, max] = r.q;
        let name = t.names.get(r.id).map(|n| csv_text(n)).unwrap_or_default();
        let _ = writeln!(
            s,
            "{},{},{},{p50},{p90},{p99},{p999},{max},{name}",
            r.table, r.id, r.n
        );
    }
    write(&out.join("summary.csv"), &s)
}

/// The same rows as `render`, in ns and with the names apart from the ids.
fn render_json(t: &Tables, rows: &[Row], view: &View) -> Value {
    let mut v = json!({});
    let latency: Vec<Value> = rows
        .iter()
        .filter(|r| view.latency(t, r.table, r.id))
        .map(|r| {
            let [p50, p90, p99, p999, max] = r.q;
            let mut row = json!({
                "table": r.table.split(" (").next(), "entity": r.id, "name": t.names.get(r.id),
                "node": t.node(r.id), "n": r.n, "p50_ns": p50, "p90_ns": p90, "p99_ns": p99,
                "p999_ns": p999, "max_ns": max,
            });
            if let Some((chain, step, topic)) = t.steps.get(r.id)
                && section(r.table) == "chains"
            {
                row["chain"] = json!(chain);
                row["step"] = json!(step);
                row["topic"] = json!(topic_name(topic));
            }
            row
        })
        .collect();
    v["latency"] = latency.into();
    if view.section("subscriptions") {
        let subs = t.sub_takes.iter().filter(|(id, _)| view.row(t, id));
        v["subscriptions"] = subs
            .map(|(id, e)| {
                json!({
                    "entity": id, "node": t.node(id), "taken": e.taken, "lost": e.lost,
                    "windows_measured": e.measured, "windows": e.present,
                })
            })
            .collect();
        let ambiguous = t.topic_ambiguous.iter().filter(|(_, n)| **n > 0);
        v["takes_not_paired"] = ambiguous
            .map(|(id, n)| json!({"entity": id, "n": n}))
            .collect();
        v["flux_drops"] = t
            .topic_drops
            .iter()
            .map(|(id, (p, r))| json!({"entity": id, "publish": p, "record": r}))
            .collect();
    }
    if view.section("flows") {
        let linked = t.flows.iter().map(|(id, (c, a))| (id, c, Some(a)));
        let blind = t.blind.iter().map(|(id, c)| (id, c, None));
        v["flows"] = linked
            .chain(blind)
            .filter(|(id, ..)| view.row(t, id))
            .map(
                |(id, c, a)| json!({"entity": id, "node": t.node(id), "linked": c, "ambiguous": a}),
            )
            .collect();
    }
    if view.section("chains") {
        v["chains"] = t
            .chains
            .iter()
            .map(|(name, (c, b))| json!({"name": name, "complete": c, "broken": b}))
            .collect();
    }
    if view.section("nodes") {
        let nodes = t.node_cpu.iter().filter(|(id, _)| view.row(t, id));
        v["nodes"] = nodes
            .map(|(id, n)| {
                let pct = (n.measured_ns > 0).then(|| n.cpu_ns * 100.0 / n.measured_ns as f64);
                json!({
                    "entity": id, "node": n.fqn, "cpu_ns": n.cpu_ns.round() as u64,
                    "measured_ns": n.measured_ns, "cpu_pct": pct,
                    "source": if n.sched { "sched" } else { "wall_bound" },
                })
            })
            .collect();
    }
    v
}

fn render(t: &Tables, rows: &[Row], view: &View) -> String {
    let mut s = String::new();
    let mut table = "";
    for r in rows.iter().filter(|r| view.latency(t, r.table, r.id)) {
        if r.table != table {
            table = r.table;
            let _ = writeln!(
                s,
                "\n{table} [us]\n{:>10} {:>10} {:>10} {:>10} {:>10}  entity",
                "n", "p50", "p90", "p99", "max"
            );
        }
        let [p50, p90, p99, _, max] = r.q.map(us);
        let _ = writeln!(
            s,
            "{:>10} {p50:>10} {p90:>10} {p99:>10} {max:>10}  {}",
            r.n,
            t.label(r.id)
        );
    }
    let subs: Vec<_> = t
        .sub_takes
        .iter()
        .filter(|(id, _)| view.row(t, id))
        .collect();
    let subscriptions = view.section("subscriptions");
    if subscriptions && !subs.is_empty() {
        let _ = writeln!(
            s,
            "\nsubscriptions\n{:>10} {:>10} {:>8} {:>9}  entity",
            "taken", "lost", "loss %", "windows"
        );
        for (id, e) in subs {
            let (taken, lost) = (&e.taken, &e.lost);
            let (l, p) = match lost {
                Some(l) if taken + l > 0 => (
                    l.to_string(),
                    format!("{:.2}", *l as f64 * 100.0 / (taken + l) as f64),
                ),
                Some(l) => (l.to_string(), "-".into()),
                None => ("-".into(), "-".into()),
            };
            let windows = format!("{}/{}", e.measured, e.present);
            let _ = writeln!(s, "{taken:>10} {l:>10} {p:>8} {windows:>9}  {id}");
        }
    }
    let ambiguous: Vec<_> = t.topic_ambiguous.iter().filter(|(_, n)| **n > 0).collect();
    if subscriptions && !ambiguous.is_empty() {
        let _ = writeln!(
            s,
            "\ntakes not paired: two publishers sent the same (topic, source_timestamp)"
        );
        for (id, n) in ambiguous {
            let _ = writeln!(s, "{n:>10}  {id}");
        }
    }
    if subscriptions && !t.topic_drops.is_empty() {
        let _ = writeln!(
            s,
            "\nflux drops\n{:>10} {:>10}  entity",
            "publish", "record"
        );
        for (id, (p, r)) in &t.topic_drops {
            let _ = writeln!(s, "{p:>10} {r:>10}  {id}");
        }
    }
    let flows: Vec<_> = t.flows.iter().filter(|(id, _)| view.row(t, id)).collect();
    let blind: Vec<_> = t.blind.iter().filter(|(id, _)| view.row(t, id)).collect();
    if view.section("flows") && !(flows.is_empty() && blind.is_empty()) {
        let _ = writeln!(s, "\nflows\n{:>10} {:>10}  entity", "linked", "ambiguous");
        for (id, (c, a)) in flows {
            let _ = writeln!(s, "{c:>10} {a:>10}  {id}");
        }
        for (id, c) in blind {
            let _ = writeln!(s, "{c:>10} {:>10}  {id}", "-");
        }
    }
    if view.section("chains") && !t.chains.is_empty() {
        let _ = writeln!(s, "\nchains\n{:>10} {:>10}  chain", "complete", "broken");
        for (name, (count, broken)) in &t.chains {
            let _ = writeln!(s, "{count:>10} {broken:>10}  {name}");
        }
    }
    let mut nodes: Vec<_> = t
        .node_cpu
        .iter()
        .filter(|(id, _)| view.row(t, id))
        .collect();
    if view.section("nodes") && !nodes.is_empty() {
        let _ = writeln!(
            s,
            "\nnode CPU over the time each had a value\n{:>10} {:>8} {:>8} {:>10}  node",
            "cpu s", "over s", "cpu %", "source"
        );
        nodes.sort_by(|a, b| b.1.cpu_ns.total_cmp(&a.1.cpu_ns));
        for (id, n) in nodes {
            let pct = if n.measured_ns > 0 {
                format!("{:.2}", n.cpu_ns * 100.0 / n.measured_ns as f64)
            } else {
                "-".into()
            };
            let _ = writeln!(
                s,
                "{:>10.3} {:>8.1} {pct:>8} {:>10}  {} {id}",
                n.cpu_ns / 1e9,
                n.measured_ns as f64 / 1e9,
                if n.sched { "sched" } else { "wall_bound" },
                n.fqn,
            );
        }
    }
    s
}

/// A recording window that carries the host's state.
struct HostAt<'a> {
    end: u64,
    len: u64,
    host: &'a HostWindow,
    cpus: BTreeMap<u32, &'a [u32]>,
}

struct Hosts<'a>(Vec<HostAt<'a>>);

impl<'a> Hosts<'a> {
    fn new(lines: &'a [WindowLine]) -> Self {
        Hosts(
            lines
                .iter()
                .filter_map(|l| {
                    Some(HostAt {
                        end: l.t_mono_ns,
                        len: l.snap.window_ns,
                        host: l.snap.host.as_ref()?,
                        cpus: l
                            .snap
                            .threads
                            .iter()
                            .map(|t| (t.tid, &t.cpus[..]))
                            .collect(),
                    })
                })
                .collect(),
        )
    }

    /// The state of the window around `t`: the lowest clock of the CPUs the thread ran on in it
    /// (all CPUs when it is not known), the hottest zone, the throttle events, and each GPU's
    /// clock, temperature and throttle reasons.
    fn context(&self, t: u64, tid: Option<u32>) -> Option<[String; 6]> {
        let w = self.0.iter().find(|w| t < w.end && t + w.len >= w.end)?;
        let h = w.host;
        let cpus = tid.and_then(|t| w.cpus.get(&t)).filter(|c| !c.is_empty());
        let mhz = match cpus {
            Some(c) => c.iter().filter_map(|&i| *h.cpu_mhz.get(i as usize)?).min(),
            None => h.cpu_mhz.iter().flatten().copied().min(),
        };
        let thermal = h.thermal.iter().map(|z| z.temp_c).reduce(f64::max);
        let gpus = |f: &dyn Fn(&orma_proto::msg::Gpu) -> String| {
            h.gpus.iter().map(f).collect::<Vec<_>>().join("|")
        };
        Some([
            mhz.map(|m| m.to_string()).unwrap_or_default(),
            thermal.map(|c| format!("{c:.1}")).unwrap_or_default(),
            h.throttle.values().sum::<u64>().to_string(),
            gpus(&|g| g.clock_mhz.map(|m| m.to_string()).unwrap_or_default()),
            gpus(&|g| g.temp_c.map(|c| format!("{c:.1}")).unwrap_or_default()),
            gpus(&|g| g.throttle.join("+")),
        ])
    }
}

/// `tails.csv`, and for the summary the max of each table's worst entity with its context.
fn tails(t: &Tables, hosts: &Hosts, view: &View) -> (String, String) {
    let mut csv = String::from(
        "table,entity,rank,ns,t_ns,cpu_mhz,thermal_max_c,throttle,gpu_clock_mhz,gpu_temp_c,gpu_throttle\n",
    );
    let mut text = String::from(
        "\ntail context (the worst entity's max; CPU MHz of its thread's CPUs, hottest zone, throttle events, GPU clock/temp/throttle)\n",
    );
    let mut any = false;
    for table in TABLES {
        let Some(rows) = t.lat.get(table) else {
            continue;
        };
        let mut worst: Option<(u64, &String, u64, When)> = None;
        for (id, v) in rows {
            let mut s: Vec<(u64, When)> = v
                .iter()
                .filter_map(|(ns, at)| Some((*ns, (*at)?)))
                .collect();
            if s.is_empty() {
                continue;
            }
            let mut sorted: Vec<u64> = v.iter().map(|x| x.0).collect();
            sorted.sort_unstable();
            let p99 = quantile(&sorted, 0.99);
            s.sort_by_key(|x| std::cmp::Reverse(x.0));
            if view.latency(t, table, id) && worst.is_none_or(|w| p99 > w.0) {
                worst = Some((p99, id, s[0].0, s[0].1));
            }
            for (rank, (ns, (at, tid))) in s
                .iter()
                .take_while(|x| x.0 >= p99)
                .take(TAIL_ROWS)
                .enumerate()
            {
                let Some(c) = hosts.context(*at, *tid) else {
                    continue;
                };
                let _ = writeln!(csv, "{table},{id},{},{ns},{at},{}", rank + 1, c.join(","));
            }
        }
        if let Some((_, id, ns, (at, tid))) = worst
            && let Some(c) = hosts.context(at, tid)
        {
            any = true;
            let _ = writeln!(
                text,
                "{table}: {} max {} us | cpu {} MHz, {} C, throttle {} | gpu {} MHz, {} C, {}",
                t.label(id),
                us(ns),
                dash(&c[0]),
                dash(&c[1]),
                c[2],
                dash(&c[3]),
                dash(&c[4]),
                dash(&c[5])
            );
        }
    }
    (csv, if any { text } else { String::new() })
}

fn dash(s: &str) -> &str {
    if s.is_empty() { "-" } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `node`: whether the node is in the window, and its CPU %.
    fn window(node: (bool, Option<f64>), recv_hz: Option<f64>) -> Window {
        let golden = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../common/orma_proto/golden/"
        );
        let line = std::fs::read(format!("{golden}window_line/line.json")).unwrap();
        let mut w: serde_json::Value = serde_json::from_slice(&line).unwrap();
        let w = &mut w["snap"];
        w["window_ns"] = 1_000_000_000.into();
        let mut one = w["nodes"][0].clone();
        one["id"] = "n:7:1:aa".into();
        one["cpu_pct"] = node.1.into();
        w["nodes"] = if node.0 {
            serde_json::json!([one])
        } else {
            serde_json::json!([])
        };
        let mut sub = w["subscriptions"][0].clone();
        sub["id"] = "s:one".into();
        sub["recv_hz"] = recv_hz.into();
        sub["lost"] = serde_json::Value::Null;
        w["subscriptions"] = serde_json::json!([sub]);
        serde_json::from_value(w.clone()).unwrap()
    }

    /// A node that lived 2 of 10 windows at 50% is 50%, not 10%; a window without a value is
    /// neither 0% nor 0 takes.
    #[test]
    fn a_mean_is_over_the_time_with_a_value() {
        let mut t = Tables::default();
        for i in 0..10 {
            let cpu = match i {
                0 | 1 => (true, Some(50.0)),
                2 => (true, None),
                _ => (false, None),
            };
            t.window(&window(cpu, (i != 3).then_some(10.0)));
        }
        let n = &t.node_cpu["n:7:1:aa"];
        assert_eq!((n.cpu_ns, n.measured_ns), (1e9, 2_000_000_000));
        let s = &t.sub_takes["s:one"];
        assert_eq!((s.taken, s.measured, s.present), (90, 9, 10));
    }
}
