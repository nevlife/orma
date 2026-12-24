//! JSON messages (design 12) and the files a recording writes (14.4). `null` means not measured,
//! 0 a measured zero; a field that is absent when unset says so. Maps keyed by pid or tid key by
//! its decimal string, as JSON objects do; serde cannot read integer keys inside tagged enums.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// `[major, minor]`.
pub type Version = [u16; 2];
pub const PROTO: Version = [1, 23];
pub const META_SCHEMA: u32 = 1;
pub const HIST_LOG2: &str = "log2";

macro_rules! types {
    ($($item:item)*) => {
        $(
            #[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
            $item
        )*
    };
}

macro_rules! enums {
    ($($item:item)*) => {
        $(
            #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
                JsonSchema)]
            #[serde(rename_all = "snake_case")]
            $item
        )*
    };
}

enums! {
    pub enum Method { Uprobe, Preload, Lttng }
    pub enum RecordMethod { Auto, Uprobe, Preload, Lttng }
    /// `host` (proto 1.15) is the host's usage each window length; it arms no source, so a
    /// client that takes it and `state` costs the observed processes nothing. `chain_alarm`
    /// (proto 1.22) monitors as `window` does.
    pub enum Stream { State, Window, EventLine, Host, ChainAlarm }
    pub enum DetailWhat { Hist, Flows, Threads }
    pub enum RecordKind { Events, Windows }
    pub enum Compression { None, Zstd }
    pub enum RecordState { Recording, Finalized, Truncated }
    pub enum EndReason { UserStop, MaxDuration, MaxSize, DiskFloor, CollectorExit, Error }
    pub enum OrmadLink { Connected, Absent, Denied, Lost }
    pub enum LttngState { Available, Absent }
    pub enum Level { Info, Warn, Error }
    pub enum PowerSource { Rapl, Ina3221 }
    pub enum CheckStatus { Pass, Fail, Unknown }
    pub enum ProbeSet {
        Discovery, Hot, Sched, Bandwidth, RclcppSymbols, Names, Gpu, Dds, Futex, Rmw, Loss,
    }
    pub enum PublishAbi { Rmw, Rcl }
    /// The uprobes on a process's executor: `rcl_wait` and the rclcpp executor tracepoints, and
    /// with `rcl_executor` also the anchors of the `rcl_executor` core it maps.
    pub enum ExecutorProbes { Stock, RclExecutor }
    pub enum CpuSource { Sched, WallBound }
    pub enum ExecutorKind { Rclcpp, Rclpy, Flux }
    pub enum CallbackKind { Sub, Timer, Service, Flux, Unknown }
    pub enum Transport { Ros, Flux }
    pub enum LostBy { Flux, Sequence, Count, Pairing }
    pub enum FlowKind { Sync, Stamp, Blind, Latest }
    /// The memory a CUDA copy touched.
    pub enum CopyKind { Pageable, Pinned, Device, Unknown }
    pub enum ChainMode { Lineage, First }
    /// How a message reached its subscription (docs/instrumentation.md 2.13): the rcl broker of
    /// the ROS 2 overhaul in its process, an rmw loan, a payload the rmw serialized into shared
    /// memory, one it serialized into its own buffer, or not known (its publish was not seen).
    pub enum DeliveryPath { Broker, Loan, Shm, Net, Unknown }
    /// The delivery path probes a process gets from what it maps: the broker anchors of the
    /// overhaul's rcl, the rcl loan functions, zenoh-c's shared memory payload, rclpy's anchors.
    pub enum DeliveryProbe { Broker, Loan, ZenohShm, Rclpy }
    /// The values of `rmw_qos_profile_t`; `unknown` also stands for a value orma does not know.
    pub enum History { SystemDefault, KeepLast, KeepAll, Unknown }
    pub enum Reliability { SystemDefault, Reliable, BestEffort, Unknown, BestAvailable }
    pub enum Durability { SystemDefault, TransientLocal, Volatile, Unknown, BestAvailable }
}

types! {
    pub struct ClientRequest {
        pub id: u64,
        #[serde(flatten)]
        pub op: ClientOp,
    }

    #[serde(tag = "op", rename_all = "snake_case")]
    pub enum ClientOp {
        Hello(Hello),
        Subscribe { streams: Vec<Stream> },
        Select(Select),
        Configure(Configure),
        RecordStart(RecordOptions),
        RecordStop { record_id: String },
        RecordList,
        RecordShow {
            #[serde(default, skip_serializing_if = "Option::is_none")]
            record_id: Option<String>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            dir: Option<String>,
        },
        Detail { entity: String, what: DetailWhat },
        ReplayOpen { dir: String },
        ReplaySeek { replay_id: String, frame: u64 },
        ReplayPlay { replay_id: String, rate: f64 },
        ReplayPause { replay_id: String },
        ReplayClose { replay_id: String },
        Export { dir: String, out: String, metrics: Vec<String> },
        Selfcheck { duration_s: f64 },
        Bye,
    }

    pub struct Hello {
        pub proto: Version,
        pub client: String,
        pub pid: u32,
    }

    /// `node`, `topic` and `exclude` are regular expressions over whole names. In
    /// `state`, `pids` also holds the processes they matched. Proto 1.5.
    #[derive(Default)]
    pub struct Selection {
        #[serde(default)]
        pub all: bool,
        #[serde(default)]
        pub pids: Vec<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub node: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub topic: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub exclude: Option<String>,
    }

    pub struct Select {
        #[serde(flatten)]
        pub selection: Selection,
        #[serde(default)]
        pub method_by_pid: BTreeMap<String, Method>,
    }

    /// Only the fields given change.
    pub struct Configure {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub window_s: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub bandwidth: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub sched: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub malloc: Option<bool>,
        /// Read each process's PSS: a walk of its page tables under its `mmap_lock`. Proto 1.7.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub pss: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub expected_hz: Option<BTreeMap<String, f64>>,
        /// CUDA driver calls. Proto 1.8.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub gpu: Option<bool>,
        /// DDS write calls. Proto 1.8.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub dds: Option<bool>,
        /// rmw publish and take calls. Proto 1.14.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub rmw: Option<bool>,
        /// Fast DDS reader losses. Proto 1.19.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub loss: Option<bool>,
        /// Futex waits of the selected threads. Proto 1.8.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub futex: Option<bool>,
        /// Replaces the chains measured end to end. Proto 1.8.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub chains: Option<Vec<ChainSpec>>,
        /// Regular expressions over node names whose outputs link to their latest inputs.
        /// Proto 1.8.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub latest_nodes: Option<Vec<String>>,
    }

    /// `topics` in order from the source; at least two. Proto 1.8.
    pub struct ChainSpec {
        pub name: String,
        pub topics: Vec<String>,
        pub mode: ChainMode,
        /// Early deadline miss detection. Proto 1.16.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub deadline: Option<ChainDeadline>,
    }

    /// An end-to-end deadline from the source's publish to the publish on the last topic, and
    /// one constraint per stage: the stage from `topics[k]` to `topics[k + 1]` is late when the
    /// publish on `topics[k]` comes more than `constraints_ns[k]` after the source's publish. A
    /// constraint below zero says the deadline is missed at the chosen probability even at once.
    pub struct ChainDeadline {
        pub deadline_ns: u64,
        pub constraints_ns: Vec<i64>,
        /// Also alarm when a constraint passes with no publish on the stage's first topic yet, and
        /// count a miss when the deadline passes with none on the last. Proto 1.23.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        pub overdue: bool,
    }

    pub struct Targets {
        #[serde(default)]
        pub all: bool,
        #[serde(default)]
        pub pids: Vec<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub node: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub topic: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub exclude: Option<String>,
    }

    /// The `orma record` options, one field each. An absent field takes orma-collectd's default.
    #[derive(Default)]
    pub struct RecordOptions {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub method: Option<RecordMethod>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub targets: Option<Targets>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub kind: Option<RecordKind>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub dir: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub max_duration_s: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub max_bytes: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub split_bytes: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub split_duration_s: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub cache_bytes: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub compression: Option<Compression>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub bandwidth: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub sched: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub malloc: Option<bool>,
        /// As in `Configure`. Proto 1.17.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub pss: Option<bool>,
        /// Proto 1.8, as in `Configure`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub gpu: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub dds: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub futex: Option<bool>,
        /// Proto 1.14.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub rmw: Option<bool>,
        /// Proto 1.19.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub loss: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub chains: Option<Vec<ChainSpec>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub latest_nodes: Option<Vec<String>>,
    }

    #[serde(tag = "type", rename_all = "snake_case")]
    pub enum ServerMessage {
        Hello(ServerHello),
        State(State),
        Window(Box<Window>),
        EventLine(EventLine),
        /// Proto 1.15.
        Host(HostUsage),
        /// Proto 1.22.
        ChainAlarm(ChainAlarm),
        Reply(Reply),
        Error(ErrorMessage),
    }

    pub struct ServerHello {
        pub proto: Version,
        pub server: String,
        pub version: String,
    }

    pub struct Reply {
        pub id: u64,
        pub ok: bool,
        #[serde(flatten)]
        pub body: ReplyBody,
    }

    /// Told apart by their fields; the request's `id` says which op it answers.
    #[serde(untagged)]
    pub enum ReplyBody {
        RecordStarted { record_id: String, dir: String },
        Recordings { recordings: Vec<Recording> },
        RecordShow { table: VerifyTable },
        Detail(Detail),
        ReplayOpened { replay_id: String },
        Selfcheck { checks: Vec<Check> },
        Empty {},
    }

    pub struct ErrorMessage {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub id: Option<u64>,
        pub code: String,
        pub message: String,
    }

    pub struct State {
        pub seq: u64,
        pub sources: Sources,
        pub monitor: Monitor,
        pub recordings: Vec<Recording>,
        /// The processes this orma-collectd's windows showed: those alive, and the latest
        /// that ended. Clients tell a restarted program from them. Proto 1.21.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub lives: Vec<Life>,
        /// Ended lives left out of `lives` for its bound.
        #[serde(default)]
        pub lives_dropped: u64,
    }

    /// One process from the first window that showed it to the last that showed it alive.
    pub struct Life {
        /// `p:<pid>:<start>`, as in `Process.id`.
        pub id: String,
        pub comm: String,
        /// The names of the nodes its windows showed, sorted.
        pub nodes: Vec<String>,
        pub first_t_mono_ns: u64,
        pub last_t_mono_ns: u64,
        pub ended: bool,
    }

    pub struct Sources {
        pub ormad: OrmadLink,
        pub lttng: LttngState,
        pub preload_processes: u32,
    }

    pub struct Monitor {
        pub running: bool,
        pub window_s: f64,
        pub selection: Selection,
        pub method_by_pid: BTreeMap<String, Method>,
        pub bandwidth: bool,
        pub sched: bool,
        pub malloc: bool,
        /// Proto 1.7.
        #[serde(default)]
        pub pss: bool,
        /// Proto 1.8.
        #[serde(default)]
        pub gpu: bool,
        #[serde(default)]
        pub dds: bool,
        #[serde(default)]
        pub futex: bool,
        /// Proto 1.14.
        #[serde(default)]
        pub rmw: bool,
        /// Proto 1.19.
        #[serde(default)]
        pub loss: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub chains: Vec<ChainSpec>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub latest_nodes: Vec<String>,
    }

    pub struct Recording {
        pub id: String,
        pub state: RecordState,
        pub dir: String,
        pub kind: RecordKind,
        pub methods: Vec<Method>,
        pub targets: Targets,
        pub started_real_ns: u64,
        pub elapsed_s: f64,
        pub bytes: u64,
        pub limits: Limits,
        pub owner: Owner,
        pub totals: Counts,
        pub per_entity: Vec<EntityCount>,
        pub per_entity_truncated: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub end_reason: Option<EndReason>,
    }

    pub struct Limits {
        pub max_duration_s: u64,
        pub max_bytes: u64,
        pub disk_floor_bytes: u64,
    }

    pub struct Owner {
        pub uid: u32,
        pub client: String,
        pub pid: u32,
        pub host: String,
    }

    pub struct Counts {
        pub events: u64,
        pub lost: u64,
    }

    pub struct EntityCount {
        pub id: String,
        pub events: u64,
        pub lost: u64,
    }

    pub struct EventLine {
        pub t_real_ns: u64,
        pub level: Level,
        pub kind: String,
        pub text: String,
        pub ids: Vec<String>,
    }

    pub struct Detail {
        pub entity: String,
        pub what: DetailWhat,
        /// By the name of the entity's latency field.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub hists: Option<BTreeMap<String, Hist>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub flows: Option<Vec<Flow>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub threads: Option<Vec<Thread>>,
    }

    /// For `log2`, bucket `i` counts `[2^i, 2^(i+1))` ns over `orma_common::BUCKETS` buckets.
    pub struct Hist {
        pub scheme: String,
        pub counts: Vec<u64>,
    }

    pub struct VerifyTable {
        pub entities: Vec<VerifyRow>,
        pub warnings: Vec<Warning>,
        pub totals: VerifyTotals,
        pub end_reason: Option<EndReason>,
        pub end_detail: Option<String>,
        /// What orma-collectd told its clients during the recording, from `event_lines.jsonl`.
        /// Proto 1.20.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub event_lines: Vec<EventLine>,
    }

    pub struct VerifyRow {
        pub id: String,
        pub events: u64,
        pub lost: u64,
        pub hz: Option<f64>,
    }

    pub struct Warning {
        pub kind: String,
        pub text: String,
        pub ids: Vec<String>,
    }

    pub struct VerifyTotals {
        pub events: u64,
        pub lost: u64,
        pub duration_s: f64,
        pub bytes: u64,
    }

    pub struct Check {
        pub item: String,
        pub status: CheckStatus,
        pub detail: String,
    }

    pub struct Window {
        pub seq: u64,
        pub replay: bool,
        pub t_mono_ns: u64,
        pub t_real_ns: u64,
        pub window_ns: u64,
        pub behind: bool,
        pub processes: Vec<Process>,
        pub threads: Vec<Thread>,
        pub nodes: Vec<Node>,
        pub executors: Vec<Executor>,
        pub callbacks: Vec<Callback>,
        pub topics: Vec<Topic>,
        pub subscriptions: Vec<Subscription>,
        pub flows: Vec<Flow>,
        /// Proto 1.8.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub spans: Vec<Span>,
        /// Proto 1.8.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub chains: Vec<Chain>,
        /// The host's GPUs, network, temperatures and clocks over the window. Proto 1.8.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub host: Option<HostWindow>,
        /// The host's processes that are not in `processes`. Proto 1.20.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub other_processes: Option<OtherProcesses>,
        pub agent: Agent,
        /// Window records only: entity id, then latency field name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub hists: Option<BTreeMap<String, BTreeMap<String, Hist>>>,
    }

    /// CPU is in % of one CPU over the window, null without an earlier sample. The sum over
    /// `processes`, `named`, `rest_cpu_pct` and `unattributed_cpu_pct` is the host's `cpu_pct`.
    pub struct OtherProcesses {
        /// Those with the most CPU and those with the most memory, 8 of each.
        pub named: Vec<HostProcess>,
        pub rest_count: u64,
        pub rest_cpu_pct: Option<f64>,
        pub rest_rss_bytes: u64,
        /// What no process of either list shows: interrupts, processes that ended within the
        /// window, and the difference of the clocks, which can make it a little negative.
        pub unattributed_cpu_pct: Option<f64>,
    }

    /// A process by its `comm`; its command line can hold secrets and is not read.
    pub struct HostProcess {
        pub pid: u32,
        pub comm: String,
        pub cpu_pct: Option<f64>,
        pub rss_bytes: u64,
    }

    pub struct Lat {
        pub n: u64,
        pub mean_ns: u64,
        pub p50_ns: u64,
        /// Proto 1.8; recordings from before read 0.
        #[serde(default)]
        pub p90_ns: u64,
        pub p99_ns: u64,
        pub p999_ns: u64,
        pub max_ns: u64,
    }

    pub struct Process {
        pub id: String,
        pub pid: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub ns_pid: Option<u32>,
        pub comm: String,
        pub ros: Option<Ros>,
        pub methods_available: Vec<Method>,
        pub method: Option<Method>,
        pub cpu_pct: Option<f64>,
        pub rss_bytes: Option<u64>,
        pub pss_bytes: Option<u64>,
        /// `RssAnon`, `RssFile` and `RssShmem` of `/proc/<pid>/status`, which add up to
        /// `rss_bytes`. Proto 1.18; recordings from before read null.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub rss_anon_bytes: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub rss_file_bytes: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub rss_shmem_bytes: Option<u64>,
        pub shared_cpu_pct: Option<f64>,
        pub threads: Vec<String>,
        pub nodes: Vec<String>,
        pub exited: bool,
        pub cold: bool,
        /// `LD_PRELOAD` processes only.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub overflow: Option<Overflow>,
        /// The `CUresult` that wedged the process's GPU (`flux_trace_gpu_wedged`); its GPU
        /// channels refuse claims, loans and takes from then on. Proto 1.7.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub flux_gpu_wedged: Option<i32>,
        /// Proto 1.8.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub cuda: Option<ProcCuda>,
        /// Device memory the process holds, from the GPU driver. Proto 1.8.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub gpu_mem_bytes: Option<u64>,
        /// Null without Fast DDS in the process, or where orma-collectd may not read its maps.
        /// Proto 1.20.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub fastdds_shm: Option<FastDdsShm>,
    }

    /// The Fast DDS shared memory segments a process maps; both empty when it uses none.
    pub struct FastDdsShm {
        /// The mapped sizes of the segments it made, which its own messages go through: the
        /// segment size configured (512 KiB by default) and Fast DDS's tables.
        pub own_bytes: Vec<u64>,
        /// The segments of other processes it receives from.
        pub opened: u32,
    }

    /// The process's CUDA driver calls over the window.
    pub struct ProcCuda {
        pub calls_hz: f64,
        pub launch_hz: f64,
        pub memcpy_bps: f64,
        pub alloc_hz: f64,
        /// Calls that returned an error.
        pub errors: u64,
        /// Time blocked in the synchronize calls.
        pub sync: Option<Lat>,
        /// The copies by the memory they touched, the kinds that had one.
        /// Proto 1.12.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub copies: Vec<CudaCopies>,
        /// Proto 1.12.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub pinned: Option<CudaPinned>,
    }

    pub struct CudaCopies {
        pub kind: CopyKind,
        pub calls_hz: f64,
        pub bps: f64,
        /// Bytes over time of the synchronous copies; null without one.
        pub sync_gbps: Option<f64>,
        /// How long an asynchronous copy call took to return; null without one.
        pub async_call_mean_ns: Option<u64>,
    }

    /// Page-locked host memory: the calls that made and released it, and what is held.
    pub struct CudaPinned {
        pub register_hz: f64,
        pub unregister_hz: f64,
        pub host_alloc_hz: f64,
        pub host_free_hz: f64,
        /// Time in `cuMemHostRegister`.
        pub register: Option<Lat>,
        /// The pinned ranges held at the window's end, of the calls orma saw.
        pub pinned_bytes: u64,
        /// Ranges not kept, the table being full.
        pub ranges_full: u64,
        /// Some memory call went by unrecorded, so a host pointer outside the ranges is unknown,
        /// not pageable.
        pub unseen: bool,
    }

    /// What the preload shim could not take, counted since it made its file.
    pub struct Overflow {
        pub threads: u64,
        pub table: u64,
        pub depth: u64,
    }

    pub struct Ros {
        pub distro: String,
        pub publish_abi: PublishAbi,
        pub tracetools_lttng: bool,
        pub gated_register: bool,
        /// Proto 1.9.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub executor_probes: Option<ExecutorProbes>,
        /// Proto 1.10.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub delivery_probes: Vec<DeliveryProbe>,
    }

    pub struct Thread {
        pub id: String,
        pub tid: u32,
        pub name: String,
        pub policy: String,
        pub prio: i32,
        pub cpu_pct: Option<f64>,
        pub in_callback_cpu_pct: Option<f64>,
        pub cpu_wait: Option<Lat>,
        /// Proto 1.8.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub futex: Option<Lat>,
        pub bucket: String,
        pub cpus: Vec<u32>,
    }

    pub struct Node {
        pub id: String,
        pub fqn: String,
        pub pid: u32,
        pub cpu_pct: Option<f64>,
        pub cpu_source: CpuSource,
        pub busy_pct: Option<f64>,
        pub cb_hz: Option<f64>,
        pub callbacks: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub malloc: Option<Malloc>,
    }

    pub struct Malloc {
        pub alloc_bps: f64,
        pub free_bps: f64,
        pub alloc_hz: f64,
    }

    pub struct Executor {
        pub id: String,
        pub kind: ExecutorKind,
        pub nodes: Vec<String>,
        pub groups: Vec<String>,
        pub callbacks: Vec<String>,
        pub busy_pct: Option<f64>,
        pub oncpu_pct: Option<f64>,
        pub wait: Option<Lat>,
        pub dispatch: Option<Lat>,
    }

    pub struct Callback {
        pub id: String,
        pub node: Option<String>,
        pub kind: CallbackKind,
        pub topic: Option<String>,
        /// The service name of a service callback. Proto 1.5.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub service: Option<String>,
        pub symbol: Option<String>,
        pub group: Option<String>,
        pub executor: Option<String>,
        pub hz: Option<f64>,
        pub expected_hz: Option<f64>,
        pub duration: Option<Lat>,
        pub oncpu_mean_ns: Option<u64>,
        pub dispatch: Option<Lat>,
        pub age: Option<Lat>,
        pub intra_pct: Option<f64>,
        pub nested: bool,
        /// Proto 1.8.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub cuda: Option<CudaUse>,
        /// Mean futex wait per run. Proto 1.8.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub futex_mean_ns: Option<u64>,
    }

    /// A callback's CUDA driver calls over the window; the means are per run of the callback.
    pub struct CudaUse {
        pub calls: u64,
        pub launches: u64,
        pub memcpy_bytes: u64,
        pub api_mean_ns: u64,
        pub sync_mean_ns: u64,
    }

    pub struct Topic {
        pub id: String,
        pub transport: Transport,
        pub name: String,
        pub publishers: Vec<String>,
        pub subscribers: Vec<String>,
        pub pub_hz: Option<f64>,
        pub expected_hz: Option<f64>,
        pub bw_bps: Option<f64>,
        pub hop: Option<Lat>,
        pub age_pub: Option<Lat>,
        pub age_take: Option<Lat>,
        pub drops: Drops,
        /// `rclcpp_publish` to the DDS write call, and the call itself. Proto 1.8.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub pub_to_dds: Option<Lat>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub dds_write: Option<Lat>,
        /// The publishers' `rmw_publish` calls. Proto 1.14.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub rmw_publish: Option<Lat>,
        /// The takes of each delivery path and their hop. Proto 1.10.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub paths: Vec<PathStat>,
        /// A publisher's loan from its borrow to its publish or return. Proto 1.10.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub loan_hold: Option<Lat>,
        /// rclpy's publish to its `rcl_publish`: the conversion from Python. Proto 1.10.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub py_convert: Option<Lat>,
        /// The publishers whose making orma saw, with their `QoS`; two publishers of one node are
        /// two entries. Proto 1.20.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub publisher_qos: Vec<PublisherQos>,
    }

    pub struct PublisherQos {
        /// As in `publishers`.
        pub publisher: String,
        pub qos: Qos,
    }

    /// The `QoS` the rmw gave an endpoint.
    pub struct Qos {
        pub history: History,
        /// The history depth; a `keep_all` endpoint's has no meaning.
        pub depth: u64,
        pub reliability: Reliability,
        pub durability: Durability,
    }

    pub struct PathStat {
        pub path: DeliveryPath,
        pub takes: u64,
        pub hop: Option<Lat>,
    }

    pub struct Drops {
        pub publish: Option<u64>,
        pub record: Option<u64>,
        pub ambiguous: Option<u64>,
    }

    pub struct Subscription {
        pub id: String,
        pub topic: String,
        pub node: String,
        pub recv_hz: Option<f64>,
        pub loss_pct: Option<f64>,
        pub lost: Option<u64>,
        pub intra_pct: Option<f64>,
        pub hop: Option<Lat>,
        pub wake: Option<Lat>,
        /// The takes of each delivery path and their hop. Proto 1.10.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub paths: Vec<PathStat>,
        /// Takes that were rmw loans. Proto 1.10.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub loaned: Option<u64>,
        /// A taken broker message or loan from its take to its release or return. Proto 1.10.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub hold: Option<Lat>,
        /// The take to its callback's start. Proto 1.10.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub deliver: Option<Lat>,
        /// rclpy's take to the end of its conversion to Python, part of `deliver`. Proto 1.10.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub py_convert: Option<Lat>,
        /// The `rmw_take_with_info` calls that took a message. Proto 1.14.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub rmw_take: Option<Lat>,
        /// Samples Fast DDS counted lost on the way (its sample lost status), and samples its
        /// history removed before they were taken, over the window; null without `loss` or
        /// without a Fast DDS reader orma saw made. Proto 1.19.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub transport_lost: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub history_evicted: Option<u64>,
        /// Publication sequence numbers skipped between takes, over the window and all publishers:
        /// what was lost on the way and what the history dropped, together. When it is not null
        /// `lost` is the same count. Null without `loss`, with an rmw that gives no number
        /// (Cyclone DDS), before the first take, and for a window some of whose records were
        /// dropped. Proto 1.20.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub seq_lost: Option<u64>,
        /// The different `QoS` of the node's subscriptions of the topic, one as a rule; empty when
        /// orma did not see them made. Proto 1.20.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub qos: Vec<Qos>,
        /// How `lost` was counted: `flux` its own drops, `sequence` skipped
        /// publication numbers, `count` publishes minus takes in the window (rcl ABI), `pairing`
        /// publishes no connected subscription took within 5 s, counted 5 s late. Null with
        /// `lost`. Proto 1.20.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub lost_by: Option<LostBy>,
    }

    pub struct Flow {
        pub id: String,
        pub kind: FlowKind,
        pub node: String,
        pub input: String,
        pub output: String,
        pub count: u64,
        pub dwell: Option<Lat>,
        pub ambiguous: u64,
    }

    /// One `liborma_span.so` span. `parent` is the span it ran inside.
    pub struct Span {
        pub id: String,
        pub name: String,
        pub pid: u32,
        pub node: Option<String>,
        pub callback: Option<String>,
        pub parent: Option<String>,
        pub hz: f64,
        pub duration: Lat,
    }

    /// One configured chain. `steps[k]` is the time from the source's publish to
    /// the publish on `topics[k + 1]`; the last is `e2e`. `broken` counts the publishes on a
    /// later topic that did not reach the source.
    pub struct Chain {
        pub name: String,
        pub mode: ChainMode,
        pub topics: Vec<String>,
        pub count: u64,
        pub e2e: Option<Lat>,
        pub steps: Vec<Option<Lat>>,
        pub broken: u64,
        /// With a `deadline` in the chain's spec. Proto 1.16.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub early: Option<ChainEarly>,
    }

    /// Over the window: `misses` instances whose end came after the deadline, and per stage the
    /// publishes on its first topic that came after its constraint.
    pub struct ChainEarly {
        pub deadline_ns: u64,
        /// With `overdue`, also the instances whose deadline passed before their end was handled.
        pub misses: u64,
        pub stages: Vec<EarlyStage>,
        /// Of `misses`, those counted when the deadline passed without the end. Proto 1.23.
        #[serde(default)]
        pub unfinished: u64,
        /// Ends handled after their instance was counted `unfinished` that came by the deadline:
        /// their records reached orma-collectd late. Proto 1.23.
        #[serde(default)]
        pub unfinished_on_time: u64,
    }

    /// One publish on `topic` that came after its stage's constraint, or with `overdue` none by
    /// then. It is sent when orma-collectd reads the publish, or reads past the constraint, if
    /// every measured process is on `preload`, else at the end of the window.
    pub struct ChainAlarm {
        pub chain: String,
        /// The stage that starts late: from `topic` to `next_topic`, counted from 0.
        pub stage: u32,
        pub topic: String,
        pub next_topic: String,
        /// `CLOCK_MONOTONIC` time of the source's publish, which tells instances apart.
        pub t_source_ns: u64,
        /// From the source's publish to the publish on `topic`. When `overdue`, the first time a
        /// start would have been late: `constraint_ns + 1`, or 1 below a constraint of 0.
        pub elapsed_ns: u64,
        pub constraint_ns: i64,
        pub deadline_ns: u64,
        /// No publish on `topic` had come when the constraint passed. Proto 1.23.
        #[serde(default)]
        pub overdue: bool,
    }

    pub struct EarlyStage {
        pub constraint_ns: i64,
        /// Alarms, the overdue ones included.
        pub alarms: u64,
        /// The latest of those publishes, from the source's publish. With `overdue`, the latest
        /// start handled after its overdue alarm.
        pub worst_ns: Option<u64>,
        /// Alarms raised when the constraint passed with no start. Proto 1.23.
        #[serde(default)]
        pub overdue: u64,
        /// Starts handled after their overdue alarm that came by the constraint: their records
        /// reached orma-collectd late. Proto 1.23.
        #[serde(default)]
        pub overdue_on_time: u64,
    }

    pub struct HostWindow {
        /// `scaling_cur_freq` by CPU number at the window's end.
        pub cpu_mhz: Vec<Option<u32>>,
        pub thermal: Vec<Thermal>,
        /// Throttle counters' increase over the window, by name.
        pub throttle: BTreeMap<String, u64>,
        pub net: Vec<NetIf>,
        pub udp: Option<Udp>,
        pub gpus: Vec<Gpu>,
        /// Proto 1.11; recordings from before read null.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub memory_bus: Option<MemoryBus>,
        /// A Jetson's fixed-function engines. Proto 1.13.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub engines: Vec<Engine>,
        /// Proto 1.15; recordings from before read null.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub usage: Option<Usage>,
        /// Proto 1.20; recordings from before read null.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub power: Option<Power>,
    }

    /// The power sensors. One rail can hold another (a package its cores, the board's input all of
    /// it), so they do not add up to a total, and orma gives none.
    pub struct Power {
        pub rails: Vec<PowerRail>,
        /// The sources without a value, and why.
        pub missing: Vec<PowerMissing>,
    }

    /// `rapl`: the mean over ormad's window, by zone (`package-0`, `package-0/core`). `ina3221`:
    /// at the window's end, by the board's label (`VDD_IN`).
    pub struct PowerRail {
        pub source: PowerSource,
        pub name: String,
        pub watts: f64,
    }

    pub struct PowerMissing {
        pub source: PowerSource,
        pub reason: String,
    }

    /// The whole machine over the window, from `/proc`.
    pub struct Usage {
        /// Busy share summed over the CPUs, in % of one CPU as `Process::cpu_pct`; null without
        /// an earlier sample.
        pub cpu_pct: Option<f64>,
        /// Busy % by CPU number; null for a CPU offline at either end.
        pub cpus: Vec<Option<f64>>,
        pub memory: Option<Memory>,
        /// Whole disks: not partitions, loop, ram or zram devices, or an eMMC's boot areas.
        pub disks: Vec<Disk>,
        /// Proto 1.18; recordings from before read null.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub dev_shm: Option<DevShm>,
    }

    /// The files of `/dev/shm` at the window's end. `bytes` is their size,
    /// `allocated_bytes` the pages they hold (`st_blocks`); a segment mapped but not written
    /// holds fewer. At most 4096 files are looked at; `truncated` says there were
    /// more.
    pub struct DevShm {
        pub files: u64,
        pub bytes: u64,
        pub allocated_bytes: u64,
        pub truncated: bool,
        /// By the name's owner: `fastdds`, `flux`, `orma`, `iceoryx`, `other`; those with a file.
        pub groups: Vec<ShmGroup>,
    }

    /// `min_file_bytes` and `max_file_bytes` are over the group's segments only: for `fastdds`
    /// the `fastrtps_<id>` and `fastdds_<id>` files, not its ports, locks and semaphores.
    pub struct ShmGroup {
        pub name: String,
        pub files: u64,
        pub bytes: u64,
        pub allocated_bytes: u64,
        pub segments: u64,
        pub min_file_bytes: Option<u64>,
        pub max_file_bytes: Option<u64>,
    }

    /// `/proc/meminfo` at the window's end.
    pub struct Memory {
        pub total_bytes: u64,
        pub available_bytes: u64,
        pub swap_total_bytes: u64,
        pub swap_free_bytes: u64,
        /// `Shmem`: tmpfs, `/dev/shm` and shared anonymous memory. Proto 1.18.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub shmem_bytes: Option<u64>,
    }

    /// `/proc/diskstats` over the window.
    pub struct Disk {
        pub name: String,
        pub read_bps: f64,
        pub write_bps: f64,
    }

    /// The `host` stream's message.
    pub struct HostUsage {
        pub t_real_ns: u64,
        pub window_ns: u64,
        pub usage: Usage,
    }

    pub struct Engine {
        pub name: String,
        pub clock_mhz: Option<u32>,
        /// The share of the window it was powered on, not of it working; null in the first
        /// window.
        pub active_pct: Option<f64>,
    }

    /// The DRAM controller (EMC) of a Jetson at the window's end: its activity counter as a
    /// share of its clock, as tegrastats shows it. Only ormad can read the counter (debugfs).
    pub struct MemoryBus {
        pub util_pct: f64,
        pub clock_mhz: u32,
        /// The share as GB/s of the board's peak, where orma-collectd knows its bus width.
        /// Proto 1.13.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub gbps: Option<f64>,
    }

    pub struct Thermal {
        pub name: String,
        pub temp_c: f64,
    }

    /// `/proc/net/dev` over the window.
    pub struct NetIf {
        pub name: String,
        pub rx_bps: f64,
        pub tx_bps: f64,
        pub rx_pps: f64,
        pub tx_pps: f64,
        pub rx_drops: u64,
        pub tx_drops: u64,
        pub rx_errors: u64,
        pub tx_errors: u64,
    }

    /// The UDP rows of `/proc/net/snmp`, increase over the window.
    pub struct Udp {
        pub in_errors: u64,
        pub rcvbuf_errors: u64,
        pub sndbuf_errors: u64,
        pub no_ports: u64,
    }

    pub struct Gpu {
        pub index: u32,
        pub name: String,
        pub util_pct: Option<f64>,
        pub mem_used_bytes: Option<u64>,
        pub mem_total_bytes: Option<u64>,
        pub clock_mhz: Option<u32>,
        pub temp_c: Option<f64>,
        pub power_w: Option<f64>,
        /// Why the clock is held down now, empty when it is not.
        pub throttle: Vec<String>,
    }

    pub struct Agent {
        pub ormad: Option<ProcUse>,
        pub collectd: ProcUse,
        pub bpf: Vec<BpfProg>,
        pub maps: Vec<MapUse>,
        pub shm: ShmUse,
        pub lttng_discarded: Option<u64>,
        pub collect_ns: u64,
        pub probes_missing: Vec<ProbeMissing>,
    }

    pub struct ProcUse {
        pub cpu_pct: Option<f64>,
        pub rss_bytes: Option<u64>,
    }

    /// Differences over the window. `pid` is null for a program shared by every process.
    pub struct BpfProg {
        pub prog: String,
        pub pid: Option<u32>,
        pub run_time_ns: u64,
        pub run_cnt: u64,
    }

    pub struct MapUse {
        pub name: String,
        pub used: u64,
        pub max: u64,
        pub memlock_bytes: u64,
    }

    pub struct ShmUse {
        pub files: u32,
        pub bytes: u64,
        pub ring_drops: u64,
    }

    pub struct ProbeMissing {
        pub pid: Option<u32>,
        pub method: Method,
        pub point: String,
        pub reason: String,
    }

    pub struct OrmadRequest {
        pub id: u64,
        #[serde(flatten)]
        pub op: OrmadOp,
    }

    #[serde(tag = "op", rename_all = "snake_case")]
    pub enum OrmadOp {
        Hello(Hello),
        Attach(Attach),
        Detach { pids: Vec<u32>, sets: Vec<ProbeSet> },
        Stream { on: bool, pids: Vec<u32> },
        Window { window_s: f64 },
        /// ormad's selfcheck items over `duration_s`, answered with a `selfcheck` reply.
        /// `pids` is orma-collectd's selection; empty: every process.
        Selfcheck { duration_s: f64, pids: Vec<u32> },
        /// Sends the records ormad holds, then answers: every record from before the request
        /// arrives ahead of the reply. Without `drain_only` the answer also waits until the
        /// attaches asked for before are in; an ending recording needs only the records.
        Flush {
            #[serde(default, skip_serializing_if = "std::ops::Not::not")]
            drain_only: bool,
        },
        Bye,
    }

    pub struct Attach {
        #[serde(flatten)]
        pub selection: Selection,
        pub sets: Vec<ProbeSet>,
        /// Thread id to the address of its slot's `cur_cb`, host ids.
        #[serde(default)]
        pub user_words: BTreeMap<String, u64>,
    }

    #[serde(tag = "type", rename_all = "snake_case")]
    pub enum OrmadMessage {
        Hello(ServerHello),
        Window(OrmadWindow),
        EventLine(EventLine),
        Reply(Reply),
        Error(ErrorMessage),
    }

    /// The kernel maps' differences over one window.
    pub struct OrmadWindow {
        pub seq: u64,
        pub t_mono_ns: u64,
        pub window_ns: u64,
        pub aggregates: Vec<Aggregate>,
        pub bpf: Vec<BpfProg>,
        pub maps: Vec<MapUse>,
        pub lost: BTreeMap<String, u64>,
        pub probes_missing: Vec<ProbeMissing>,
        /// ormad's own CPU over the window and its RSS. Proto 1.4.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub usage: Option<ProcUse>,
        /// The attaches and detaches that ended since the last window. Proto 1.7.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub probe_changes: Vec<ProbeChange>,
        /// Proto 1.11; null where the machine has no EMC counter.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub memory_bus: Option<MemoryBus>,
        /// The mean power of each RAPL zone over the window, which only root may read; null
        /// without a zone or an earlier reading. Proto 1.20.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub rapl: Option<Vec<RaplZone>>,
    }

    pub struct RaplZone {
        pub name: String,
        pub watts: f64,
    }

    /// One program attached to or detached from the points of one file: the
    /// kernel patched code and flushed TLBs on the CPUs then, monotonic ns.
    pub struct ProbeChange {
        pub from_ns: u64,
        pub to_ns: u64,
        pub attach: bool,
        pub prog: String,
        /// `None`: every process mapping the file.
        pub pid: Option<u32>,
        pub points: u32,
    }

    /// One table row's difference over a window (`orma_table_entry`, kinds `ORMA_AGG_*`). `tid`
    /// is 0 for a row a kernel map keeps per process.
    #[derive(Eq)]
    pub struct Aggregate {
        pub pid: u32,
        pub tid: u32,
        pub kind: u16,
        pub src: u16,
        pub entry: u32,
        pub key: u64,
        pub count: u64,
        pub sum: u64,
        pub max: u64,
        pub hist: Vec<u64>,
    }

    pub struct WindowLine {
        pub t_mono_ns: u64,
        pub t_real_ns: u64,
        pub snap: Window,
    }

    pub struct RecordMeta {
        pub schema: u32,
        pub orma_version: String,
        pub id: String,
        pub host: Host,
        pub ros: Vec<ProcessRos>,
        pub flux_contract: Option<String>,
        pub options: RecordOptions,
        pub methods_by_pid: BTreeMap<String, Method>,
        pub owner: Owner,
        pub started: Instant,
        pub ended: Option<Instant>,
        pub state: RecordState,
        pub end_reason: Option<EndReason>,
        pub end_detail: Option<String>,
        pub probes_missing: Vec<ProbeMissing>,
        pub gaps: Vec<Gap>,
        pub counts: BTreeMap<String, Counts>,
        pub drops: RecordDrops,
        pub files: Vec<String>,
        pub bytes: u64,
        /// The host's settings that change what a measurement means, read at the start and at
        /// the end; an unreadable one is left out. Proto 1.7.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        pub system_start: BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        pub system_end: BTreeMap<String, String>,
        /// Proto 1.7.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub interference: Option<Interference>,
        /// When `CLOCK_REALTIME` stepped during the recording, monotonic ns. Wall-clock ages and
        /// timestamp pairings near these are not to be trusted. Proto 1.7.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub realtime_steps: Vec<u64>,
        /// ormad's attaches and detaches during the recording. Proto 1.7.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub probe_changes: Vec<ProbeChange>,
        /// The protocol of the orma-collectd that wrote the recording, which says the fields its
        /// windows could hold. Proto 1.20; recordings from before read null.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub proto: Option<Version>,
    }

    /// Kernel counters over a recording, end minus start. Per CPU vectors are
    /// indexed by CPU number.
    pub struct Interference {
        /// `/proc/interrupts` by row; the numbered (device) rows are summed into `dev`.
        pub interrupts: BTreeMap<String, Vec<u64>>,
        pub softirqs: BTreeMap<String, Vec<u64>>,
        pub vmstat: BTreeMap<String, u64>,
        /// `total` of `/proc/pressure/<resource>`, by `<resource>.some` and `<resource>.full`.
        pub pressure_us: BTreeMap<String, u64>,
        /// Time a hypervisor ran something else, from `/proc/stat`.
        pub steal_ticks: Vec<u64>,
        pub threads: Vec<ThreadCounters>,
    }

    /// A target thread's faults and scheduler statistics; from its start when it began during
    /// the recording.
    pub struct ThreadCounters {
        pub pid: u32,
        pub tid: u32,
        pub comm: String,
        pub minflt: u64,
        pub majflt: u64,
        pub run_ns: u64,
        pub wait_ns: u64,
        pub slices: u64,
    }

    pub struct Host {
        pub hostname: String,
        pub kernel: String,
        pub arch: String,
        pub cpus: u32,
    }

    pub struct ProcessRos {
        pub pid: u32,
        pub starttime: u64,
        pub ros: Ros,
        pub rmw: Option<String>,
        pub libraries: Vec<Library>,
    }

    pub struct Library {
        pub path: String,
        pub build_id: Option<String>,
    }

    pub struct Instant {
        pub mono_ns: u64,
        pub real_ns: u64,
    }

    pub struct Gap {
        pub from_ns: u64,
        pub to_ns: u64,
        pub source: String,
        pub reason: String,
    }

    pub struct RecordDrops {
        pub shm_ring: u64,
        pub ormad_ring: u64,
        pub lttng: u64,
    }
}

/// Values of `ErrorMessage::code`; a reader keeps any other as text.
pub mod code {
    pub const PROTO_MAJOR: &str = "proto_major";
    pub const UNKNOWN_OP: &str = "unknown_op";
    pub const BAD_REQUEST: &str = "bad_request";
}

pub const CLIENT_OPS: &[&str] = &[
    "hello",
    "subscribe",
    "select",
    "configure",
    "record_start",
    "record_stop",
    "record_list",
    "record_show",
    "detail",
    "replay_open",
    "replay_seek",
    "replay_play",
    "replay_pause",
    "replay_close",
    "export",
    "selfcheck",
    "bye",
];

impl ErrorMessage {
    pub fn new(id: Option<u64>, code: &str, message: impl Into<String>) -> Self {
        ErrorMessage {
            id,
            code: code.to_string(),
            message: message.into(),
        }
    }
}

/// A client request from a JSON payload, or the error to answer it with (12.3).
pub fn parse_request(payload: &[u8]) -> Result<ClientRequest, ErrorMessage> {
    let value: serde_json::Value = serde_json::from_slice(payload)
        .map_err(|e| ErrorMessage::new(None, code::BAD_REQUEST, e.to_string()))?;
    let id = value.get("id").and_then(serde_json::Value::as_u64);
    let op = value
        .get("op")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    if !CLIENT_OPS.contains(&op) {
        return Err(ErrorMessage::new(
            id,
            code::UNKNOWN_OP,
            format!("unknown op {op:?}"),
        ));
    }
    serde_json::from_value(value)
        .map_err(|e| ErrorMessage::new(id, code::BAD_REQUEST, e.to_string()))
}

/// The client's `proto` against ours: majors must match (12.3).
pub fn check_proto(id: u64, client: Version) -> Result<(), ErrorMessage> {
    if client[0] == PROTO[0] {
        return Ok(());
    }
    Err(ErrorMessage::new(
        Some(id),
        code::PROTO_MAJOR,
        format!(
            "client speaks {}.{}, server {}.{}",
            client[0], client[1], PROTO[0], PROTO[1]
        ),
    ))
}

/// The JSON Schema `schema/v1.json`: every top-level type under `$defs`.
pub fn schema() -> serde_json::Value {
    let mut generator = schemars::generate::SchemaSettings::draft2020_12().into_generator();
    let roots = [
        ("ClientRequest", generator.subschema_for::<ClientRequest>()),
        ("ServerMessage", generator.subschema_for::<ServerMessage>()),
        ("OrmadRequest", generator.subschema_for::<OrmadRequest>()),
        ("OrmadMessage", generator.subschema_for::<OrmadMessage>()),
        ("WindowLine", generator.subschema_for::<WindowLine>()),
        ("RecordMeta", generator.subschema_for::<RecordMeta>()),
    ];
    let defs = generator.take_definitions(true);
    for (name, root) in &roots {
        assert_eq!(
            root.get("$ref").and_then(|r| r.as_str()),
            Some(&*format!("#/$defs/{name}"))
        );
    }
    serde_json::json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "orma protocol 1",
        "$defs": defs,
    })
}
