//! Every uprobe program, where it attaches and in which probe set (design 2, 6.1, 12.8).

use crate::libs::Lib;

/// Probe sets of the protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Set {
    Discovery,
    Hot,
    Bandwidth,
    RclcppSymbols,
    /// The node of each callback, for processes ormad attached to late (design 2.1.4).
    Names,
    Sched,
    Gpu,
    Dds,
    Futex,
    Rmw,
    Loss,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sym {
    /// `ros_trace_<name>`. The gated `ros_trace_do_<name>` is not attached: a uprobe cannot
    /// open the gate (design 2.4).
    Trace(&'static str),
    Name(&'static str),
    /// The front of a mangled name (design 2.1.2). `true`: overloads all attach.
    Prefix(&'static str, bool),
    /// A symbol only the dbgsym file has, by the front of its name.
    Debug(&'static str),
    /// Each of these the library exports; at least one.
    Names(&'static [&'static str]),
}

/// Which files of the library get the program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cond {
    Always,
    /// `ros_trace_rmw_publish(message)`: Humble.
    RclAbi,
    Rclcpp16,
    Rclcpp28,
    /// A librcl.so with the broker anchors of the ROS 2 overhaul (`RCL_IPC_CONTRACT`).
    RclIpc,
    /// An rclpy module with the conversion anchors of the overhaul (`RCLPY_CONTRACT`).
    RclpyAnchors,
    /// Cyclone DDS 0.10: 11 renamed `nn_defrag_*`, hides them, and moved the arguments of
    /// `ddsi_new_proxy_writer` (design 20.16.1).
    Cyclone010,
}

#[derive(Clone, Copy, Debug)]
pub struct Prog {
    /// The eBPF function's name.
    pub name: &'static str,
    /// The collection point, as `probes_missing` names it: the catalog's event name.
    pub point: &'static str,
    pub lib: Lib,
    pub set: Set,
    pub ret: bool,
    pub sym: Sym,
    pub cond: Cond,
}

const fn p(name: &'static str, lib: Lib, set: Set, sym: Sym) -> Prog {
    Prog {
        name,
        point: name,
        lib,
        set,
        ret: false,
        sym,
        cond: Cond::Always,
    }
}

const fn tp(name: &'static str, set: Set) -> Prog {
    p(name, Lib::Tracetools, set, Sym::Trace(name))
}

const fn cxx(name: &'static str, point: &'static str, sym: Sym, cond: Cond) -> Prog {
    Prog {
        name,
        point,
        lib: Lib::Rclcpp,
        set: Set::RclcppSymbols,
        ret: false,
        sym,
        cond,
    }
}

use Set::{Bandwidth, Dds, Discovery, Gpu, Hot, Loss, Rmw};

// CUDA driver functions by entry program (design 20.1): the `_v2` names cuda.h maps the API to,
// with their per-thread default stream variants. The names without `_v2` take 32-bit sizes and
// serve only binaries built before CUDA 3.2.
const CUDA_LAUNCH: &[&str] = &[
    "cuLaunchKernel",
    "cuLaunchKernel_ptsz",
    "cuLaunchKernelEx",
    "cuLaunchKernelEx_ptsz",
    "cuLaunchCooperativeKernel",
    "cuLaunchCooperativeKernel_ptsz",
];
const CUDA_GRAPH_LAUNCH: &[&str] = &["cuGraphLaunch", "cuGraphLaunch_ptsz"];
const CUDA_MEMCPY: &[&str] = &["cuMemcpy", "cuMemcpy_ptds"];
const CUDA_MEMCPY_HTOD: &[&str] = &["cuMemcpyHtoD_v2", "cuMemcpyHtoD_v2_ptds"];
const CUDA_MEMCPY_DTOH: &[&str] = &["cuMemcpyDtoH_v2", "cuMemcpyDtoH_v2_ptds"];
const CUDA_MEMCPY_DTOD: &[&str] = &["cuMemcpyDtoD_v2", "cuMemcpyDtoD_v2_ptds"];
const CUDA_MEMCPY_ASYNC: &[&str] = &["cuMemcpyAsync", "cuMemcpyAsync_ptsz"];
const CUDA_MEMCPY_HTOD_ASYNC: &[&str] = &["cuMemcpyHtoDAsync_v2", "cuMemcpyHtoDAsync_v2_ptsz"];
const CUDA_MEMCPY_DTOH_ASYNC: &[&str] = &["cuMemcpyDtoHAsync_v2", "cuMemcpyDtoHAsync_v2_ptsz"];
const CUDA_MEMCPY_DTOD_ASYNC: &[&str] = &["cuMemcpyDtoDAsync_v2", "cuMemcpyDtoDAsync_v2_ptsz"];
const CUDA_MEMCPY_PEER: &[&str] = &["cuMemcpyPeer", "cuMemcpyPeer_ptds"];
const CUDA_MEMCPY_PEER_ASYNC: &[&str] = &["cuMemcpyPeerAsync", "cuMemcpyPeerAsync_ptsz"];
const CUDA_MEMCPY_2D: &[&str] = &["cuMemcpy2D_v2", "cuMemcpy2D_v2_ptds"];
const CUDA_MEMCPY_2D_ASYNC: &[&str] = &["cuMemcpy2DAsync_v2", "cuMemcpy2DAsync_v2_ptsz"];
const CUDA_MEMCPY_3D: &[&str] = &["cuMemcpy3D_v2", "cuMemcpy3D_v2_ptds"];
const CUDA_MEMCPY_3D_ASYNC: &[&str] = &["cuMemcpy3DAsync_v2", "cuMemcpy3DAsync_v2_ptsz"];
const CUDA_SYNC_STREAM: &[&str] = &["cuStreamSynchronize", "cuStreamSynchronize_ptsz"];
const CUDA_SYNC_CTX: &[&str] = &["cuCtxSynchronize", "cuCtxSynchronize_v2"];
const CUDA_SYNC_EVENT: &[&str] = &["cuEventSynchronize"];
const CUDA_ALLOC: &[&str] = &[
    "cuMemAlloc_v2",
    "cuMemAllocAsync",
    "cuMemAllocAsync_ptsz",
    "cuMemAllocManaged",
];
const CUDA_ALLOC_HOST: &[&str] = &["cuMemHostAlloc", "cuMemAllocHost_v2"];
const CUDA_FREE: &[&str] = &["cuMemFree_v2", "cuMemFreeAsync", "cuMemFreeAsync_ptsz"];
const CUDA_FREE_HOST: &[&str] = &["cuMemFreeHost"];
const CUDA_HOST_REGISTER: &[&str] = &["cuMemHostRegister_v2"];
const CUDA_HOST_UNREGISTER: &[&str] = &["cuMemHostUnregister"];

const CUDA_ENTRIES: [(&str, &[&str]); 25] = [
    ("cuda_launch", CUDA_LAUNCH),
    ("cuda_graph_launch", CUDA_GRAPH_LAUNCH),
    ("cuda_memcpy", CUDA_MEMCPY),
    ("cuda_memcpy_htod", CUDA_MEMCPY_HTOD),
    ("cuda_memcpy_dtoh", CUDA_MEMCPY_DTOH),
    ("cuda_memcpy_dtod", CUDA_MEMCPY_DTOD),
    ("cuda_memcpy_async", CUDA_MEMCPY_ASYNC),
    ("cuda_memcpy_htod_async", CUDA_MEMCPY_HTOD_ASYNC),
    ("cuda_memcpy_dtoh_async", CUDA_MEMCPY_DTOH_ASYNC),
    ("cuda_memcpy_dtod_async", CUDA_MEMCPY_DTOD_ASYNC),
    ("cuda_memcpy_peer", CUDA_MEMCPY_PEER),
    ("cuda_memcpy_peer_async", CUDA_MEMCPY_PEER_ASYNC),
    ("cuda_memcpy_2d", CUDA_MEMCPY_2D),
    ("cuda_memcpy_2d_async", CUDA_MEMCPY_2D_ASYNC),
    ("cuda_memcpy_3d", CUDA_MEMCPY_3D),
    ("cuda_memcpy_3d_async", CUDA_MEMCPY_3D_ASYNC),
    ("cuda_sync_stream", CUDA_SYNC_STREAM),
    ("cuda_sync_ctx", CUDA_SYNC_CTX),
    ("cuda_sync_event", CUDA_SYNC_EVENT),
    ("cuda_alloc", CUDA_ALLOC),
    ("cuda_alloc_host", CUDA_ALLOC_HOST),
    ("cuda_free", CUDA_FREE),
    ("cuda_free_host", CUDA_FREE_HOST),
    ("cuda_host_register", CUDA_HOST_REGISTER),
    ("cuda_host_unregister", CUDA_HOST_UNREGISTER),
];

const CUDA_ALL_LEN: usize = {
    let mut n = 0;
    let mut i = 0;
    while i < CUDA_ENTRIES.len() {
        n += CUDA_ENTRIES[i].1.len();
        i += 1;
    }
    n
};

/// Every function of the entry programs, for `cuda_ret`.
const CUDA_ALL: [&str; CUDA_ALL_LEN] = {
    let mut out = [""; CUDA_ALL_LEN];
    let (mut k, mut i) = (0, 0);
    while i < CUDA_ENTRIES.len() {
        let mut j = 0;
        while j < CUDA_ENTRIES[i].1.len() {
            out[k] = CUDA_ENTRIES[i].1[j];
            k += 1;
            j += 1;
        }
        i += 1;
    }
    out
};

const fn cuda(i: usize) -> Prog {
    Prog {
        point: "cuda_call",
        ..p(
            CUDA_ENTRIES[i].0,
            Lib::Cuda,
            Gpu,
            Sym::Names(CUDA_ENTRIES[i].1),
        )
    }
}

/// Cyclone DDS's writes; `rmw_publish` calls `dds_write_ts`, the serialized publish
/// `dds_forwardcdr`.
const CYCLONE_WRITE: &[&str] = &[
    "dds_write",
    "dds_write_ts",
    "dds_writecdr",
    "dds_forwardcdr",
];
/// `DataWriter::write` overloads: `(void*)` and `(void*, WriteParams&)` in Fast DDS 2 (rmw's
/// requests and responses call the latter), `(const void*)` and its siblings in Fast DDS 3.
const FASTDDS_WRITE: Sym = Sym::Prefix("_ZN8eprosima7fastdds3dds10DataWriter5writeE", true);
/// `DataWriter::write_w_timestamp` overloads, which rmw's publish calls.
const FASTDDS_WRITE_TS: Sym = Sym::Prefix(
    "_ZN8eprosima7fastdds3dds10DataWriter17write_w_timestampE",
    true,
);

/// The one-argument `DataReaderHistory::remove_change_sub` of Fast DDS 2 and 3 (design 20.15); the
/// take path calls the two-argument one.
const FASTDDS_HISTORY_REMOVE: Sym = Sym::Names(&[
    "_ZN8eprosima7fastdds3dds6detail17DataReaderHistory17remove_change_subEPNS_8fastrtps4rtps13\
     CacheChange_tE",
    "_ZN8eprosima7fastdds3dds6detail17DataReaderHistory17remove_change_subEPNS0_4rtps13\
     CacheChange_tE",
]);

/// The takes with a `rmw_message_info_t` (librcl makes no other of one message but a loan's).
const RMW_TAKES: Sym = Sym::Names(&[
    "rmw_take_with_info",
    "rmw_take_serialized_message_with_info",
]);
/// Every publish librcl makes (design 20.18.1), and those whose message may open with a Header.
const RMW_PUBLISHES: Sym = Sym::Names(&[
    "rmw_publish",
    "rmw_publish_serialized_message",
    "rmw_publish_loaned_message",
]);
const RMW_PUBLISHES_STAMPED: Sym = Sym::Names(&["rmw_publish", "rmw_publish_loaned_message"]);
/// The takes whose message has no Header in front.
const RMW_TAKES_RAW: Sym = Sym::Names(&[
    "rmw_take_serialized_message_with_info",
    "rmw_take_dynamic_message_with_info",
]);
/// Every take of one message librcl makes (`rmw_take_sequence` it makes for no executor).
const RMW_TAKES_ALL: Sym = Sym::Names(&[
    "rmw_take_with_info",
    "rmw_take_serialized_message_with_info",
    "rmw_take_dynamic_message_with_info",
    "rmw_take_loaned_message_with_info",
]);

const RMW_ACTUAL_QOS: Sym = Sym::Names(&[
    "rmw_publisher_get_actual_qos",
    "rmw_subscription_get_actual_qos",
]);

pub const PROGS: &[Prog] = &[
    // Discovery: init, registration and fini, every process (design 6.1).
    tp("rcl_init", Discovery),
    tp("rcl_node_init", Discovery),
    tp("rmw_publisher_init", Discovery),
    tp("rcl_publisher_init", Discovery),
    tp("rmw_subscription_init", Discovery),
    tp("rcl_subscription_init", Discovery),
    tp("rclcpp_subscription_init", Discovery),
    tp("rclcpp_subscription_callback_added", Discovery),
    tp("rcl_service_init", Discovery),
    tp("rclcpp_service_callback_added", Discovery),
    tp("rcl_client_init", Discovery),
    tp("rcl_timer_init", Discovery),
    tp("rclcpp_timer_callback_added", Discovery),
    tp("rclcpp_timer_link_node", Discovery),
    tp("rclcpp_callback_register", Discovery),
    p(
        "rcl_timer_fini",
        Lib::Rcl,
        Discovery,
        Sym::Name("rcl_timer_fini"),
    ),
    p(
        "flux_channel_init",
        Lib::Flux,
        Discovery,
        Sym::Name("flux_trace_channel_init"),
    ),
    p(
        "flux_endpoint_init",
        Lib::Flux,
        Discovery,
        Sym::Name("flux_trace_endpoint_init"),
    ),
    p(
        "flux_gpu_wedged",
        Lib::Flux,
        Discovery,
        Sym::Name("flux_trace_gpu_wedged"),
    ),
    // Hot: per message and per callback, the selected processes only.
    tp("rclcpp_publish", Hot),
    tp("rclcpp_intra_publish", Hot),
    tp("rcl_publish", Hot),
    Prog {
        point: "rmw_publish_ret",
        ..p(
            "rmw_publish",
            Lib::RmwImplementation,
            Hot,
            RMW_PUBLISHES_STAMPED,
        )
    },
    Prog {
        point: "rmw_publish_ret",
        ..p(
            "rmw_publish_raw",
            Lib::RmwImplementation,
            Hot,
            Sym::Name("rmw_publish_serialized_message"),
        )
    },
    Prog {
        ret: true,
        ..p(
            "rmw_publish_ret",
            Lib::RmwImplementation,
            Hot,
            RMW_PUBLISHES,
        )
    },
    Prog {
        name: "rmw_publish_rcl",
        point: "rmw_publish_rcl",
        cond: Cond::RclAbi,
        ..tp("rmw_publish", Hot)
    },
    Prog {
        point: "rmw_take",
        ..p(
            "rmw_take",
            Lib::RmwImplementation,
            Hot,
            Sym::Name("rmw_take_with_info"),
        )
    },
    Prog {
        point: "rmw_take",
        ..p("rmw_take_raw", Lib::RmwImplementation, Hot, RMW_TAKES_RAW)
    },
    Prog {
        point: "rmw_take",
        ..p(
            "rmw_take_loaned",
            Lib::RmwImplementation,
            Hot,
            Sym::Name("rmw_take_loaned_message_with_info"),
        )
    },
    Prog {
        point: "rmw_take",
        ret: true,
        ..p("rmw_take_ret", Lib::RmwImplementation, Hot, RMW_TAKES_ALL)
    },
    tp("rcl_take", Hot),
    tp("rclcpp_take", Hot),
    tp("callback_start", Hot),
    tp("callback_end", Hot),
    tp("rclcpp_executor_get_next_ready", Hot),
    tp("rclcpp_executor_wait_for_work", Hot),
    tp("rclcpp_executor_execute", Hot),
    Prog {
        point: "rcl_wait_enter",
        ..p("rcl_wait", Lib::Rcl, Hot, Sym::Name("rcl_wait"))
    },
    Prog {
        point: "rcl_wait_exit",
        ret: true,
        ..p("rcl_wait_ret", Lib::Rcl, Hot, Sym::Name("rcl_wait"))
    },
    p("flux_claim", Lib::Flux, Hot, Sym::Name("flux_trace_claim")),
    p("flux_loan", Lib::Flux, Hot, Sym::Name("flux_trace_loan")),
    p(
        "flux_loan_end",
        Lib::Flux,
        Hot,
        Sym::Name("flux_trace_loan_end"),
    ),
    p(
        "flux_commit",
        Lib::Flux,
        Hot,
        Sym::Name("flux_trace_commit"),
    ),
    p("flux_take", Lib::Flux, Hot, Sym::Name("flux_trace_take")),
    p(
        "flux_release",
        Lib::Flux,
        Hot,
        Sym::Name("flux_trace_release"),
    ),
    p(
        "flux_refused",
        Lib::Flux,
        Hot,
        Sym::Name("flux_trace_refused"),
    ),
    p("flux_wait", Lib::Flux, Hot, Sym::Name("flux_trace_wait")),
    p("flux_wake", Lib::Flux, Hot, Sym::Name("flux_trace_wake")),
    p(
        "flux_callback_start",
        Lib::Flux,
        Hot,
        Sym::Name("flux_trace_callback_start"),
    ),
    p(
        "flux_callback_end",
        Lib::Flux,
        Hot,
        Sym::Name("flux_trace_callback_end"),
    ),
    p(
        "flux_py_gil",
        Lib::Flux,
        Hot,
        Sym::Name("flux_trace_py_gil"),
    ),
    p(
        "flux_py_ready",
        Lib::Flux,
        Hot,
        Sym::Name("flux_trace_py_ready"),
    ),
    p(
        "flux_record_drop",
        Lib::Flux,
        Hot,
        Sym::Name("flux_trace_record_drop"),
    ),
    p(
        "flux_held_drop",
        Lib::Flux,
        Hot,
        Sym::Name("flux_trace_held_drop"),
    ),
    p(
        "flux_callback_input",
        Lib::Flux,
        Hot,
        Sym::Name("flux_trace_callback_input"),
    ),
    // The rcl_executor core, which waits and claims without rcl_wait and the rclcpp executor
    // tracepoints (docs/instrumentation.md 2.12). Only its processes map the file.
    Prog {
        point: "rcl_wait_enter",
        ..p(
            "rcl_executor_wait_enter",
            Lib::RclExecutor,
            Hot,
            Sym::Name("rcl_executor_trace_wait_enter"),
        )
    },
    Prog {
        point: "rcl_wait_exit",
        ..p(
            "rcl_executor_wait_exit",
            Lib::RclExecutor,
            Hot,
            Sym::Name("rcl_executor_trace_wait_exit"),
        )
    },
    Prog {
        point: "rcl_executor_claim",
        ..p(
            "rcl_executor_next",
            Lib::RclExecutor,
            Hot,
            Sym::Name("rcl_executor_next_excluding"),
        )
    },
    Prog {
        point: "rcl_executor_claim",
        ..p(
            "rcl_executor_claimed",
            Lib::RclExecutor,
            Hot,
            Sym::Name("rcl_executor_trace_item_claimed"),
        )
    },
    Prog {
        point: "rcl_executor_complete",
        ..p(
            "rcl_executor_completed",
            Lib::RclExecutor,
            Hot,
            Sym::Name("rcl_executor_trace_item_completed"),
        )
    },
    // Delivery paths of the overhaul (docs/instrumentation.md 2.13). The broker and rclpy anchors
    // only on files that export their contract; the loan functions are every rcl's.
    Prog {
        cond: Cond::RclIpc,
        ..p(
            "rcl_ipc_publish",
            Lib::Rcl,
            Hot,
            Sym::Name("rcl_ipc_trace_publish"),
        )
    },
    Prog {
        cond: Cond::RclIpc,
        ..p(
            "rcl_ipc_take",
            Lib::Rcl,
            Hot,
            Sym::Name("rcl_ipc_trace_take"),
        )
    },
    Prog {
        cond: Cond::RclIpc,
        ..p(
            "rcl_ipc_release",
            Lib::Rcl,
            Hot,
            Sym::Name("rcl_ipc_trace_release"),
        )
    },
    p(
        "rcl_loan_borrow",
        Lib::Rcl,
        Hot,
        Sym::Name("rcl_borrow_loaned_message"),
    ),
    Prog {
        point: "rcl_loan_borrow",
        ret: true,
        ..p(
            "rcl_loan_borrow_ret",
            Lib::Rcl,
            Hot,
            Sym::Name("rcl_borrow_loaned_message"),
        )
    },
    p(
        "rcl_loan_publish",
        Lib::Rcl,
        Hot,
        Sym::Name("rcl_publish_loaned_message"),
    ),
    Prog {
        point: "rmw_loan_return",
        ..p(
            "rmw_loan_return_pub",
            Lib::RmwImplementation,
            Hot,
            Sym::Name("rmw_return_loaned_message_from_publisher"),
        )
    },
    p(
        "rcl_loan_take",
        Lib::Rcl,
        Hot,
        Sym::Name("rcl_take_loaned_message"),
    ),
    Prog {
        point: "rmw_loan_return",
        ..p(
            "rmw_loan_return_sub",
            Lib::RmwImplementation,
            Hot,
            Sym::Name("rmw_return_loaned_message_from_subscription"),
        )
    },
    p(
        "zenoh_shm_payload",
        Lib::Zenohc,
        Hot,
        Sym::Name("z_bytes_from_shm_mut"),
    ),
    Prog {
        point: "rclpy_take_converted",
        cond: Cond::RclpyAnchors,
        ..p(
            "rclpy_take_converted",
            Lib::Rclpy,
            Hot,
            Sym::Name("rclpy_trace_take_converted"),
        )
    },
    Prog {
        cond: Cond::RclpyAnchors,
        ..p(
            "rclpy_publish_enter",
            Lib::Rclpy,
            Hot,
            Sym::Name("rclpy_trace_publish_enter"),
        )
    },
    p("span_begin", Lib::Span, Hot, Sym::Name("orma_span_begin")),
    p("span_end", Lib::Span, Hot, Sym::Name("orma_span_end")),
    // rclcpp C++ symbols, by rclcpp major (design 2.1.2, 4.5).
    cxx(
        "rclcpp_publisher_setup_intra",
        "rclcpp_publisher_setup_intra",
        Sym::Prefix("_ZN6rclcpp13PublisherBase19setup_intra_processE", false),
        Cond::Always,
    ),
    cxx(
        "rclcpp_subscription_setup_intra",
        "rclcpp_subscription_setup_intra",
        Sym::Prefix("_ZN6rclcpp16SubscriptionBase19setup_intra_processE", false),
        Cond::Always,
    ),
    cxx(
        "rclcpp_ipm_insert_sub_id_for_pub",
        "rclcpp_ipm_insert_sub_id_for_pub",
        Sym::Prefix(
            "_ZN6rclcpp12experimental19IntraProcessManager21insert_sub_id_for_pubE",
            false,
        ),
        Cond::Always,
    ),
    cxx(
        "rclcpp_group_add_subscription",
        "rclcpp_group_add_subscription",
        Sym::Prefix("_ZN6rclcpp13CallbackGroup16add_subscriptionE", false),
        Cond::Always,
    ),
    cxx(
        "rclcpp_group_add_timer",
        "rclcpp_group_add_timer",
        Sym::Prefix("_ZN6rclcpp13CallbackGroup9add_timerE", false),
        Cond::Always,
    ),
    cxx(
        "rclcpp_publisher_base",
        "rclcpp_publisher_base",
        Sym::Prefix("_ZN6rclcpp13PublisherBaseC", false),
        Cond::Always,
    ),
    cxx(
        "rclcpp_executor",
        "rclcpp_executor",
        Sym::Prefix("_ZN6rclcpp8ExecutorC", true),
        Cond::Always,
    ),
    cxx(
        "rclcpp_executor_add_group",
        "rclcpp_executor_add_group",
        Sym::Prefix("_ZN6rclcpp8Executor25add_callback_group_to_mapE", false),
        Cond::Rclcpp16,
    ),
    cxx(
        "rclcpp_collector",
        "rclcpp_collector",
        Sym::Prefix("_ZN6rclcpp9executors25ExecutorEntitiesCollectorC", false),
        Cond::Rclcpp28,
    ),
    cxx(
        "rclcpp_collector_add_group_to_collection",
        "rclcpp_collector_add_group_to_collection",
        Sym::Prefix(
            "_ZN6rclcpp9executors25ExecutorEntitiesCollector32add_callback_group_to_collectionE",
            false,
        ),
        Cond::Rclcpp28,
    ),
    cxx(
        "rclcpp_collector_add_group",
        "rclcpp_collector_add_group",
        Sym::Prefix(
            "_ZN6rclcpp9executors25ExecutorEntitiesCollector18add_callback_groupE",
            false,
        ),
        Cond::Rclcpp28,
    ),
    Prog {
        set: Set::Names,
        ..cxx(
            "rclcpp_execute_16",
            "rclcpp_callback_owner",
            Sym::Prefix("_ZN6rclcpp8Executor22execute_any_executableE", false),
            Cond::Rclcpp16,
        )
    },
    Prog {
        set: Set::Names,
        ..cxx(
            "rclcpp_execute_28",
            "rclcpp_callback_owner",
            Sym::Prefix("_ZN6rclcpp8Executor22execute_any_executableE", false),
            Cond::Rclcpp28,
        )
    },
    // DDS serialized size, opt-in (design 2.1.2).
    Prog {
        point: "dds_serialized_size",
        ..p(
            "fastdds_serialize",
            Lib::Fastdds,
            Bandwidth,
            Sym::Prefix(
                "_ZN23rmw_fastrtps_shared_cpp11TypeSupport9serializeE",
                false,
            ),
        )
    },
    Prog {
        point: "dds_serialized_size",
        ret: true,
        ..p(
            "fastdds_serialize_ret",
            Lib::Fastdds,
            Bandwidth,
            Sym::Prefix(
                "_ZN23rmw_fastrtps_shared_cpp11TypeSupport9serializeE",
                false,
            ),
        )
    },
    Prog {
        point: "dds_serialized_size",
        ..p(
            "cyclone_from_sample",
            Lib::Cyclone,
            Bandwidth,
            Sym::Debug("_ZL23serdata_rmw_from_sample"),
        )
    },
    Prog {
        point: "dds_serialized_size",
        ret: true,
        ..p(
            "cyclone_from_sample_ret",
            Lib::Cyclone,
            Bandwidth,
            Sym::Debug("_ZL23serdata_rmw_from_sample"),
        )
    },
    // CUDA driver calls, opt-in (design 20.1, 20.1.1).
    cuda(0),
    cuda(1),
    cuda(2),
    cuda(3),
    cuda(4),
    cuda(5),
    cuda(6),
    cuda(7),
    cuda(8),
    cuda(9),
    cuda(10),
    cuda(11),
    cuda(12),
    cuda(13),
    cuda(14),
    cuda(15),
    cuda(16),
    cuda(17),
    cuda(18),
    cuda(19),
    cuda(20),
    cuda(21),
    cuda(22),
    cuda(23),
    cuda(24),
    Prog {
        point: "cuda_call",
        ret: true,
        ..p("cuda_ret", Lib::Cuda, Gpu, Sym::Names(&CUDA_ALL))
    },
    // DDS writes, opt-in (design 20.2).
    Prog {
        point: "dds_write",
        ..p("cyclone_write", Lib::Ddsc, Dds, Sym::Names(CYCLONE_WRITE))
    },
    Prog {
        point: "dds_write",
        ret: true,
        ..p(
            "cyclone_write_ret",
            Lib::Ddsc,
            Dds,
            Sym::Names(CYCLONE_WRITE),
        )
    },
    Prog {
        point: "dds_write",
        ..p("fastdds_write", Lib::Fastrtps, Dds, FASTDDS_WRITE)
    },
    Prog {
        point: "dds_write",
        ret: true,
        ..p("fastdds_write_ret", Lib::Fastrtps, Dds, FASTDDS_WRITE)
    },
    Prog {
        point: "dds_write",
        ..p("fastdds_write_ts", Lib::Fastrtps, Dds, FASTDDS_WRITE_TS)
    },
    Prog {
        point: "dds_write",
        ret: true,
        ..p("fastdds_write_ts_ret", Lib::Fastrtps, Dds, FASTDDS_WRITE_TS)
    },
    // rmw publish and take calls, opt-in (design 20.13).
    Prog {
        point: "rmw_call",
        ..p(
            "rmw_publish_call",
            Lib::RmwImplementation,
            Rmw,
            Sym::Name("rmw_publish"),
        )
    },
    Prog {
        point: "rmw_call",
        ret: true,
        ..p(
            "rmw_publish_call_ret",
            Lib::RmwImplementation,
            Rmw,
            Sym::Name("rmw_publish"),
        )
    },
    Prog {
        point: "rmw_call",
        ..p(
            "rmw_take_call",
            Lib::RmwImplementation,
            Rmw,
            Sym::Name("rmw_take_with_info"),
        )
    },
    Prog {
        point: "rmw_call",
        ret: true,
        ..p(
            "rmw_take_call_ret",
            Lib::RmwImplementation,
            Rmw,
            Sym::Name("rmw_take_with_info"),
        )
    },
    // The publication sequence number of each message taken (design 20.16.4).
    Prog {
        point: "rmw_take_seq",
        ..p("rmw_take_seq", Lib::RmwImplementation, Loss, RMW_TAKES)
    },
    Prog {
        point: "rmw_take_seq",
        ret: true,
        ..p("rmw_take_seq_ret", Lib::RmwImplementation, Loss, RMW_TAKES)
    },
    // The QoS the rmw gave each endpoint librcl makes (design 20.16.3).
    Prog {
        point: "rmw_qos",
        ..p("rmw_qos", Lib::RmwImplementation, Discovery, RMW_ACTUAL_QOS)
    },
    Prog {
        point: "rmw_qos",
        ret: true,
        ..p(
            "rmw_qos_ret",
            Lib::RmwImplementation,
            Discovery,
            RMW_ACTUAL_QOS,
        )
    },
    // Fast DDS reader losses (design 20.15). The constructors name the readers whenever init
    // events are on; they run once per reader.
    Prog {
        point: "dds_reader",
        ..p(
            "fastdds_reader_new",
            Lib::Fastrtps,
            Discovery,
            Sym::Prefix("_ZN8eprosima7fastdds3dds14DataReaderImplC", false),
        )
    },
    Prog {
        point: "dds_reader",
        ..p(
            "fastdds_history_new",
            Lib::Fastrtps,
            Discovery,
            Sym::Prefix("_ZN8eprosima7fastdds3dds6detail17DataReaderHistoryC", false),
        )
    },
    Prog {
        point: "dds_loss",
        ..p(
            "fastdds_sample_lost",
            Lib::Fastrtps,
            Loss,
            Sym::Prefix(
                "_ZN8eprosima7fastdds3dds14DataReaderImpl25update_sample_lost_statusE",
                false,
            ),
        )
    },
    Prog {
        point: "dds_loss",
        ..p(
            "fastdds_history_remove",
            Lib::Fastrtps,
            Loss,
            FASTDDS_HISTORY_REMOVE,
        )
    },
    // Cyclone DDS 0.10 reader losses (design 20.15.4): a reader and a proxy writer's
    // defragmenter named whenever init events are on, once each; the samples it completes.
    Prog {
        point: "dds_endpoint",
        ..p(
            "cyclone_reader_new",
            Lib::Ddsc,
            Discovery,
            Sym::Name("ddsi_new_reader"),
        )
    },
    Prog {
        point: "dds_endpoint",
        cond: Cond::Cyclone010,
        ..p(
            "cyclone_proxy_writer_new",
            Lib::Ddsc,
            Discovery,
            Sym::Name("ddsi_new_proxy_writer"),
        )
    },
    Prog {
        point: "dds_endpoint",
        cond: Cond::Cyclone010,
        ret: true,
        ..p(
            "cyclone_proxy_writer_new_ret",
            Lib::Ddsc,
            Discovery,
            Sym::Name("ddsi_new_proxy_writer"),
        )
    },
    Prog {
        point: "dds_endpoint",
        ..p(
            "cyclone_defrag_new",
            Lib::Ddsc,
            Discovery,
            Sym::Name("nn_defrag_new"),
        )
    },
    Prog {
        point: "dds_endpoint",
        ret: true,
        ..p(
            "cyclone_defrag_new_ret",
            Lib::Ddsc,
            Discovery,
            Sym::Name("nn_defrag_new"),
        )
    },
    Prog {
        point: "dds_sample",
        ..p(
            "cyclone_sample",
            Lib::Ddsc,
            Loss,
            Sym::Name("nn_defrag_rsample"),
        )
    },
    Prog {
        point: "dds_sample",
        ret: true,
        ..p(
            "cyclone_sample_ret",
            Lib::Ddsc,
            Loss,
            Sym::Name("nn_defrag_rsample"),
        )
    },
];

pub const SCHED_PROGS: [&str; 2] = ["sched_switch", "sched_wakeup"];
/// Tracepoints of the `syscalls` system, named as their programs (design 20.4).
pub const FUTEX_PROGS: [&str; 4] = [
    "sys_enter_futex",
    "sys_exit_futex",
    "sys_enter_futex_waitv",
    "sys_exit_futex_waitv",
];

/// Events a process shows once per entity: they name what the hot events carry, so they go to
/// every client that watches the process, streamed or not.
pub fn naming(event: u16) -> bool {
    use orma_common::events::*;
    matches!(
        event,
        ORMA_EV_RCL_INIT
            | ORMA_EV_RCL_NODE_INIT
            | ORMA_EV_RMW_PUBLISHER_INIT
            | ORMA_EV_RCL_PUBLISHER_INIT
            | ORMA_EV_RMW_SUBSCRIPTION_INIT
            | ORMA_EV_RCL_SUBSCRIPTION_INIT
            | ORMA_EV_RCLCPP_SUBSCRIPTION_INIT
            | ORMA_EV_RCLCPP_SUBSCRIPTION_CALLBACK_ADDED
            | ORMA_EV_RCL_SERVICE_INIT
            | ORMA_EV_RCLCPP_SERVICE_CALLBACK_ADDED
            | ORMA_EV_RCL_CLIENT_INIT
            | ORMA_EV_RCL_TIMER_INIT
            | ORMA_EV_RCLCPP_TIMER_CALLBACK_ADDED
            | ORMA_EV_RCLCPP_TIMER_LINK_NODE
            | ORMA_EV_RCLCPP_CALLBACK_REGISTER
            | ORMA_EV_RCL_TIMER_FINI
            ..=ORMA_EV_RMW_PUBLISHER_TOPIC
                | ORMA_EV_RCLCPP_EXECUTOR_ADD_GROUP
                | ORMA_EV_RCLCPP_CALLBACK_OWNER
                | ORMA_EV_FLUX_CHANNEL_INIT
                | ORMA_EV_FLUX_ENDPOINT_INIT
                | ORMA_EV_DDS_READER
                | ORMA_EV_DDS_ENDPOINT
                | ORMA_EV_RMW_QOS
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use orma_common::{catalog, events::*};

    #[test]
    fn every_point_is_a_catalog_event() {
        for p in PROGS {
            assert!(
                catalog::CATALOG.iter().any(|e| e.name == p.point),
                "{} is no event",
                p.point
            );
        }
    }

    #[test]
    fn program_names_are_unique() {
        let mut names: Vec<_> = PROGS.iter().map(|p| p.name).collect();
        names.sort_unstable();
        let n = names.len();
        names.dedup();
        assert_eq!(names.len(), n);
    }

    #[test]
    fn every_cuda_function_has_one_entry_program_and_the_return() {
        let gpu: Vec<&Prog> = PROGS.iter().filter(|p| p.set == Gpu).collect();
        let names = |p: &Prog| match p.sym {
            Sym::Names(n) => n.to_vec(),
            _ => panic!("{} is not attached by names", p.name),
        };
        let mut entries: Vec<&str> = gpu
            .iter()
            .filter(|p| !p.ret)
            .flat_map(|p| names(p))
            .collect();
        let n = entries.len();
        entries.sort_unstable();
        entries.dedup();
        assert_eq!(entries.len(), n, "a function in two entry programs");
        let rets: Vec<&&Prog> = gpu.iter().filter(|p| p.ret).collect();
        assert_eq!(rets.len(), 1);
        let mut all = names(rets[0]);
        all.sort_unstable();
        assert_eq!(all, entries);
        assert!(entries.contains(&"cuMemcpyHtoDAsync_v2_ptsz"));
        assert!(
            gpu.iter()
                .all(|p| p.lib == Lib::Cuda && p.point == "cuda_call")
        );
    }

    #[test]
    fn the_rcl_executor_programs_attach_to_the_core_only() {
        let core: Vec<&Prog> = PROGS
            .iter()
            .filter(|p| p.name.starts_with("rcl_executor_"))
            .collect();
        assert_eq!(core.len(), 5);
        assert!(
            core.iter()
                .all(|p| p.lib == Lib::RclExecutor && p.set == Hot && !p.ret)
        );
        for anchor in orma_common::RCL_EXECUTOR_ANCHORS {
            assert!(core.iter().any(|p| p.sym == Sym::Name(anchor)), "{anchor}");
        }
        let on_core = PROGS.iter().filter(|p| p.lib == Lib::RclExecutor).count();
        assert_eq!(on_core, core.len());
    }

    #[test]
    fn the_delivery_anchors_attach_by_contract() {
        let on = |name: &str| PROGS.iter().find(|p| p.name == name).unwrap();
        for anchor in orma_common::RCL_IPC_ANCHORS {
            let p = PROGS.iter().find(|p| p.sym == Sym::Name(anchor)).unwrap();
            assert_eq!(
                (p.lib, p.set, p.cond),
                (Lib::Rcl, Hot, Cond::RclIpc),
                "{anchor}"
            );
        }
        for anchor in orma_common::RCLPY_ANCHORS {
            let p = PROGS.iter().find(|p| p.sym == Sym::Name(anchor)).unwrap();
            assert_eq!(
                (p.lib, p.cond),
                (Lib::Rclpy, Cond::RclpyAnchors),
                "{anchor}"
            );
        }
        // Only the borrow needs its return; every other delivery point is an entry.
        assert!(on("rcl_loan_borrow_ret").ret);
        let delivery = [
            "rcl_ipc_publish",
            "rcl_ipc_take",
            "rcl_ipc_release",
            "rcl_loan_borrow",
            "rcl_loan_publish",
            "rmw_loan_return_pub",
            "rcl_loan_take",
            "rmw_loan_return_sub",
            "zenoh_shm_payload",
        ];
        assert!(delivery.iter().all(|n| !on(n).ret && on(n).set == Hot));
        assert_eq!(on("zenoh_shm_payload").lib, Lib::Zenohc);
    }

    #[test]
    fn naming_events_are_the_rare_ones() {
        assert!(naming(ORMA_EV_RCL_NODE_INIT));
        assert!(naming(ORMA_EV_CALLBACK_CODE));
        assert!(naming(ORMA_EV_RMW_SUBSCRIPTION_TOPIC));
        assert!(naming(ORMA_EV_RCLCPP_GROUP_ADD_SUBSCRIPTION));
        assert!(naming(ORMA_EV_RCLCPP_CALLBACK_OWNER));
        assert!(!naming(ORMA_EV_RMW_PUBLISH));
        assert!(!naming(ORMA_EV_RCL_PUBLISH));
        assert!(!naming(ORMA_EV_RMW_TAKE));
        assert!(!naming(ORMA_EV_CALLBACK_START));
        assert!(!naming(ORMA_EV_DDS_SERIALIZED_SIZE));
        assert!(!naming(ORMA_EV_FLUX_COMMIT));
        assert!(!naming(ORMA_EV_DDS_WRITE));
        assert!(!naming(ORMA_EV_CUDA_CALL));
        assert!(!naming(ORMA_EV_SPAN_BEGIN));
        assert!(!naming(ORMA_EV_FUTEX_WAIT));
        assert!(!naming(ORMA_EV_RCL_EXECUTOR_CLAIM));
        assert!(!naming(ORMA_EV_RCL_EXECUTOR_COMPLETE));
        assert!(naming(ORMA_EV_DDS_READER));
        assert!(!naming(ORMA_EV_DDS_LOSS));
        assert!(naming(ORMA_EV_DDS_ENDPOINT));
        assert!(naming(ORMA_EV_RMW_QOS));
        assert!(!naming(ORMA_EV_RMW_TAKE_SEQ));
        assert!(!naming(ORMA_EV_DDS_SAMPLE));
    }

    /// The real file of `lib` under the sourced distro's `lib` (Cyclone's is one level down), or
    /// none outside a ROS environment.
    fn distro_lib(lib: Lib) -> Option<String> {
        let dir = std::path::PathBuf::from("/opt/ros")
            .join(std::env::var("ROS_DISTRO").ok()?)
            .join("lib");
        let mut dirs = vec![
            dir.clone(),
            dir.join("x86_64-linux-gnu"),
            dir.join("aarch64-linux-gnu"),
        ];
        dirs.retain(|d| d.is_dir());
        dirs.iter()
            .flat_map(|d| std::fs::read_dir(d).unwrap().map(|e| e.unwrap().path()))
            .filter(|p| !p.is_symlink())
            .map(|p| p.to_string_lossy().into_owned())
            .find(|p| Lib::of(p) == Some(lib))
    }

    /// Each program of `points` finds one function in `path`.
    fn find_one_each(lib: Lib, path: &str, points: &[&str], count: usize) {
        let (_, file) = crate::libs::read(lib, std::path::Path::new("/"), path).unwrap();
        let progs: Vec<&Prog> = PROGS
            .iter()
            .filter(|p| p.lib == lib && points.contains(&p.point))
            .collect();
        assert_eq!(progs.len(), count);
        for p in progs {
            let offsets = match p.sym {
                Sym::Name(n) => vec![file.symbols[n]],
                Sym::Names(names) => (names.iter())
                    .filter_map(|n| file.symbols.get(*n).copied())
                    .collect(),
                Sym::Prefix(prefix, all) => {
                    crate::libs::by_prefix(&file.symbols, prefix, all).unwrap()
                }
                _ => unreachable!("{}", p.name),
            };
            assert_eq!(offsets.len(), 1, "{} in {path}", p.name);
        }
    }

    /// Against the Fast DDS of the sourced ROS distro, which every install has (design 20.15).
    #[test]
    fn the_loss_programs_find_one_function_each_in_fast_dds() {
        if std::env::var_os("ROS_DISTRO").is_none() {
            eprintln!("skipped: no ROS distro sourced");
            return;
        }
        let path = distro_lib(Lib::Fastrtps).expect("the distro's Fast DDS");
        find_one_each(Lib::Fastrtps, &path, &["dds_reader", "dds_loss"], 4);
    }

    /// Against the sourced distro's Cyclone DDS, when it is installed (design 20.15.4).
    #[test]
    fn the_loss_programs_find_one_function_each_in_cyclone_dds() {
        let Some(path) = distro_lib(Lib::Ddsc) else {
            eprintln!("skipped: no Cyclone DDS in the sourced distro");
            return;
        };
        let points = ["dds_endpoint", "dds_sample"];
        let (_, file) = crate::libs::read(Lib::Ddsc, std::path::Path::new("/"), &path).unwrap();
        if file.symbols.contains_key("dds_psmx_init_generic") {
            // 11: no program attaches, the names without a condition are reported missing.
            for p in PROGS.iter().filter(|p| points.contains(&p.point)) {
                let Sym::Name(n) = p.sym else { unreachable!() };
                let applies = crate::probes::Kernel::applies(p, &file);
                assert!(!applies || !file.symbols.contains_key(n), "{}", p.name);
                assert_eq!(applies, p.cond == Cond::Always, "{}", p.name);
            }
            return;
        }
        find_one_each(Lib::Ddsc, &path, &points, 7);
    }
}
