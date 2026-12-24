//! Event numbers and records (design 13.4). cbindgen writes
//! `orma_preload/include/orma_preload/orma_events.h` from this file, so the names are the C names. Numbers are only ever added. Handles and pointers are u64
//! identifiers; `stamp` is the 8 bytes at the message (`sec` low, `nanosec` high), 0 when unread.
//! A payload's strings follow it in the order its comment names, each NUL-terminated.
#![allow(non_camel_case_types)]

pub const ORMA_EV_PAD: u16 = 0;

// ros_trace_* in libtracetools.so (design 2.1).
pub const ORMA_EV_RCL_INIT: u16 = 1;
pub const ORMA_EV_RCL_NODE_INIT: u16 = 2;
pub const ORMA_EV_RMW_PUBLISHER_INIT: u16 = 3;
pub const ORMA_EV_RCL_PUBLISHER_INIT: u16 = 4;
pub const ORMA_EV_RCLCPP_PUBLISH: u16 = 5;
pub const ORMA_EV_RCLCPP_INTRA_PUBLISH: u16 = 6;
pub const ORMA_EV_RCL_PUBLISH: u16 = 7;
pub const ORMA_EV_RMW_PUBLISH: u16 = 8;
/// `ros_trace_rmw_publish(message)` of the rcl publish ABI (Humble, design 2.7.1).
pub const ORMA_EV_RMW_PUBLISH_RCL: u16 = 9;
pub const ORMA_EV_RMW_SUBSCRIPTION_INIT: u16 = 10;
pub const ORMA_EV_RCL_SUBSCRIPTION_INIT: u16 = 11;
pub const ORMA_EV_RCLCPP_SUBSCRIPTION_INIT: u16 = 12;
pub const ORMA_EV_RCLCPP_SUBSCRIPTION_CALLBACK_ADDED: u16 = 13;
pub const ORMA_EV_RMW_TAKE: u16 = 14;
pub const ORMA_EV_RCL_TAKE: u16 = 15;
pub const ORMA_EV_RCLCPP_TAKE: u16 = 16;
pub const ORMA_EV_RCL_SERVICE_INIT: u16 = 17;
pub const ORMA_EV_RCLCPP_SERVICE_CALLBACK_ADDED: u16 = 18;
pub const ORMA_EV_RCL_CLIENT_INIT: u16 = 19;
pub const ORMA_EV_RCL_TIMER_INIT: u16 = 20;
pub const ORMA_EV_RCLCPP_TIMER_CALLBACK_ADDED: u16 = 21;
pub const ORMA_EV_RCLCPP_TIMER_LINK_NODE: u16 = 22;
pub const ORMA_EV_RCLCPP_CALLBACK_REGISTER: u16 = 23;
pub const ORMA_EV_CALLBACK_START: u16 = 24;
pub const ORMA_EV_CALLBACK_END: u16 = 25;
/// No payload.
pub const ORMA_EV_RCLCPP_EXECUTOR_GET_NEXT_READY: u16 = 26;
pub const ORMA_EV_RCLCPP_EXECUTOR_WAIT_FOR_WORK: u16 = 27;
pub const ORMA_EV_RCLCPP_EXECUTOR_EXECUTE: u16 = 28;

// ROS points without a trace function (design 2.1.2).
pub const ORMA_EV_RCL_WAIT_ENTER: u16 = 64;
pub const ORMA_EV_RCL_WAIT_EXIT: u16 = 65;
pub const ORMA_EV_RCL_TIMER_FINI: u16 = 66;
pub const ORMA_EV_RCLCPP_PUBLISHER_BASE: u16 = 67;
pub const ORMA_EV_RCLCPP_PUBLISHER_SETUP_INTRA: u16 = 68;
pub const ORMA_EV_RCLCPP_SUBSCRIPTION_SETUP_INTRA: u16 = 69;
pub const ORMA_EV_RCLCPP_IPM_INSERT_SUB_ID_FOR_PUB: u16 = 70;
pub const ORMA_EV_RCLCPP_GROUP_ADD_SUBSCRIPTION: u16 = 71;
pub const ORMA_EV_RCLCPP_GROUP_ADD_TIMER: u16 = 72;
pub const ORMA_EV_RCLCPP_EXECUTOR: u16 = 73;
pub const ORMA_EV_RCLCPP_COLLECTOR: u16 = 74;
pub const ORMA_EV_RCLCPP_COLLECTOR_ADD_GROUP_TO_COLLECTION: u16 = 75;
pub const ORMA_EV_RCLCPP_COLLECTOR_ADD_GROUP: u16 = 76;
pub const ORMA_EV_CALLBACK_CODE: u16 = 77;
pub const ORMA_EV_RMW_SUBSCRIPTION_TOPIC: u16 = 78;
pub const ORMA_EV_RMW_PUBLISHER_TOPIC: u16 = 79;
pub const ORMA_EV_DDS_SERIALIZED_SIZE: u16 = 80;
/// rclcpp 16 (Humble) `Executor::add_callback_group_to_map`: `object` is the executor, `arg` the
/// group. Jazzy reaches the executor through the collector events instead.
pub const ORMA_EV_RCLCPP_EXECUTOR_ADD_GROUP: u16 = 81;
/// The entity and node of a callback, read from the rclcpp objects the executor runs, for
/// processes ormad attached to after their entities were made (design 2.1.4).
pub const ORMA_EV_RCLCPP_CALLBACK_OWNER: u16 = 82;
/// The DDS write call under `rmw_publish`: Cyclone DDS `dds_write`, `dds_writecdr`, Fast DDS
/// `DataWriter::write`, `write_w_timestamp` (design 20.2). Written when the call returns.
pub const ORMA_EV_DDS_WRITE: u16 = 83;
/// The `rcl_executor` core claimed a ready item (`rcl_executor_trace_item_claimed`, uprobe only;
/// docs/instrumentation.md 2.12).
pub const ORMA_EV_RCL_EXECUTOR_CLAIM: u16 = 84;
/// The core's item completed (`rcl_executor_trace_item_completed`, uprobe only).
pub const ORMA_EV_RCL_EXECUTOR_COMPLETE: u16 = 85;

// Delivery paths of the ROS 2 overhaul (docs/instrumentation.md 2.13): the rcl broker's anchors,
// the rcl loan functions, zenoh-c's shared memory payload and rclpy's conversion anchors.
/// The broker queued a message for its own readers (`rcl_ipc_trace_publish`).
pub const ORMA_EV_RCL_IPC_PUBLISH: u16 = 86;
/// A reader took a broker message (`rcl_ipc_trace_take`).
pub const ORMA_EV_RCL_IPC_TAKE: u16 = 87;
/// A broker message a reader took was released (`rcl_ipc_trace_release`); `handle` is it.
pub const ORMA_EV_RCL_IPC_RELEASE: u16 = 88;
/// `rcl_borrow_loaned_message`, written when it returns.
pub const ORMA_EV_RCL_LOAN_BORROW: u16 = 89;
/// `rcl_publish_loaned_message` was called.
pub const ORMA_EV_RCL_LOAN_PUBLISH: u16 = 90;
/// `rcl_take_loaned_message` was called: the `rmw_take` inside it took a loan.
pub const ORMA_EV_RCL_LOAN_TAKE: u16 = 91;
/// `rmw_return_loaned_message_from_publisher` or `_from_subscription` was called: rcl's returns
/// and rclpy's own go through them.
pub const ORMA_EV_RMW_LOAN_RETURN: u16 = 92;
/// zenoh-c's `z_bytes_from_shm_mut`: `rmw_zenoh` made a payload of shared memory; `handle` is the
/// bytes object.
pub const ORMA_EV_ZENOH_SHM_PAYLOAD: u16 = 93;
/// rclpy converted a taken message to Python (`rclpy_trace_take_converted`).
pub const ORMA_EV_RCLPY_TAKE_CONVERTED: u16 = 94;
/// rclpy began a publish, before converting the Python message (`rclpy_trace_publish_enter`);
/// `handle` is the rcl publisher.
pub const ORMA_EV_RCLPY_PUBLISH_ENTER: u16 = 95;

// CUDA driver API in libcuda.so (design 20.1). Written when the call returns.
pub const ORMA_EV_CUDA_CALL: u16 = 96;

/// The `rmw_publish` or `rmw_take_with_info` call of `librmw_implementation.so`, whose
/// `ros_trace_rmw_publish` and `ros_trace_rmw_take` points lie inside it (design 20.13). Written
/// when the call returns.
pub const ORMA_EV_RMW_CALL: u16 = 97;

/// A Fast DDS `DataReaderImpl` or its `DataReaderHistory` began its constructor (design 20.15).
/// The rmw subscription the same thread creates next owns it.
pub const ORMA_EV_DDS_READER: u16 = 98;

/// A Fast DDS reader lost samples before the application took them (design 20.15): its sample
/// lost status rose, or its history removed a sample not taken.
pub const ORMA_EV_DDS_LOSS: u16 = 99;

/// A Cyclone DDS reader was made, or the defragmenter of a proxy writer (design 20.15.4); the
/// string is the DDS topic. A reader is owned by the rmw subscription the same thread creates
/// next.
pub const ORMA_EV_DDS_ENDPOINT: u16 = 100;

/// A Cyclone DDS proxy writer's defragmenter completed sample `seq` (design 20.15.4).
pub const ORMA_EV_DDS_SAMPLE: u16 = 101;

/// librcl asked the rmw for the actual `QoS` of a publisher or subscription it is making (design
/// 20.16.3), before the `rcl_publisher_init` or `rcl_subscription_init` with the same rmw handle.
pub const ORMA_EV_RMW_QOS: u16 = 102;

/// A message taken and its publication sequence number (design 20.16.4).
pub const ORMA_EV_RMW_TAKE_SEQ: u16 = 103;

// liborma_span.so, the opt-in markers inside callbacks (design 20.5).
pub const ORMA_EV_SPAN_BEGIN: u16 = 104;
pub const ORMA_EV_SPAN_END: u16 = 105;

/// A publish call of librcl returned (design 20.18.1); replaces the rmw's point, `RMW_PUBLISH`.
pub const ORMA_EV_RMW_PUBLISH_RET: u16 = 106;

// flux_trace_* of flux_trace_contract_3 (design 11.2).
pub const ORMA_EV_FLUX_CHANNEL_INIT: u16 = 128;
pub const ORMA_EV_FLUX_CLAIM: u16 = 129;
pub const ORMA_EV_FLUX_LOAN: u16 = 130;
pub const ORMA_EV_FLUX_LOAN_END: u16 = 131;
pub const ORMA_EV_FLUX_COMMIT: u16 = 132;
pub const ORMA_EV_FLUX_TAKE: u16 = 133;
pub const ORMA_EV_FLUX_RELEASE: u16 = 134;
pub const ORMA_EV_FLUX_REFUSED: u16 = 135;
pub const ORMA_EV_FLUX_WAIT: u16 = 136;
pub const ORMA_EV_FLUX_WAKE: u16 = 137;
pub const ORMA_EV_FLUX_CALLBACK_START: u16 = 138;
pub const ORMA_EV_FLUX_CALLBACK_END: u16 = 139;
pub const ORMA_EV_FLUX_ENDPOINT_INIT: u16 = 140;
pub const ORMA_EV_FLUX_PY_GIL: u16 = 141;
pub const ORMA_EV_FLUX_PY_READY: u16 = 142;
pub const ORMA_EV_FLUX_RECORD_DROP: u16 = 143;
/// Once per process, when a sticky CUDA error wedges its GPU; a flux build before it has none.
pub const ORMA_EV_FLUX_GPU_WEDGED: u16 = 144;
/// A commit held for its callback's end was dropped; a flux build before it has none.
pub const ORMA_EV_FLUX_HELD_DROP: u16 = 145;
/// A frame a join gives its callback; a flux build before it has none.
pub const ORMA_EV_FLUX_CALLBACK_INPUT: u16 = 146;

// Kernel scheduler (design 2.3).
pub const ORMA_EV_SCHED_SWITCH: u16 = 192;
pub const ORMA_EV_SCHED_WAKEUP: u16 = 193;
/// A futex wait of a selected thread, written when the system call returns (design 20.4).
pub const ORMA_EV_FUTEX_WAIT: u16 = 194;

/// Event numbers stay below this, so `orma_shm_header.missing` has a bit for each.
pub const ORMA_EV_LIMIT: u16 = 256;

/// A string's bytes with its NUL; longer ones are cut and flagged.
pub const ORMA_STRING_MAX: usize = 255;
pub const ORMA_RECORD_ALIGN: usize = 8;
pub const ORMA_RECORD_TRUNCATED: u32 = 1;
/// The record's point is an `rcl_executor` anchor in place of the stock function of its event:
/// `rcl_wait_enter` and `rcl_wait_exit` from the core's wait, `wait_set` then the executor.
pub const ORMA_RECORD_RCL_EXECUTOR: u32 = 2;
/// "ORMAEV1\0" read as a little-endian u64.
pub const ORMA_EVFILE_MAGIC: u64 = 0x0031_5645_414D_524F;
pub const ORMA_GID_MAX: usize = 24;

// Values of flux's arguments (design 11.3).
pub const ORMA_FLUX_CLAIM_OK: i32 = 0;
pub const ORMA_FLUX_CLAIM_RECLAIMED: i32 = 1;
pub const ORMA_FLUX_CLAIM_BACKPRESSURE: i32 = 2;
pub const ORMA_FLUX_CLAIM_NOT_PUBLISHER: i32 = 3;
pub const ORMA_FLUX_CLAIM_TOO_LARGE: i32 = 5;
pub const ORMA_FLUX_CLAIM_FENCE_FAILED: i32 = 6;
pub const ORMA_FLUX_CLAIM_GPU_WEDGED: i32 = 7;
pub const ORMA_FLUX_LOAN_COMMITTED: i32 = 0;
pub const ORMA_FLUX_LOAN_ABORTED: i32 = 1;
pub const ORMA_FLUX_LOAN_TOO_LARGE: i32 = 2;
pub const ORMA_FLUX_LOAN_FENCE_FAILED: i32 = 3;
pub const ORMA_FLUX_LOAN_NOT_PUBLISHER: i32 = 4;
pub const ORMA_FLUX_LOAN_GPU_WEDGED: i32 = 5;
pub const ORMA_FLUX_WAKE_TIMEOUT: i32 = 0;
pub const ORMA_FLUX_WAKE_SOURCE: i32 = 1;
pub const ORMA_FLUX_WAKE_CONTROL: i32 = 2;
pub const ORMA_FLUX_WAKE_ALREADY: i32 = 3;
/// Only from flux builds before EINTR was retried; later ones keep waiting after a signal.
pub const ORMA_FLUX_WAKE_SIGNAL: i32 = 4;
pub const ORMA_FLUX_REFUSED_MAX_BORROW: i32 = 0;
pub const ORMA_FLUX_REFUSED_NO_READER: i32 = 1;
pub const ORMA_FLUX_REFUSED_CONTENDED: i32 = 2;
pub const ORMA_FLUX_REFUSED_BAD_FRAME: i32 = 3;
pub const ORMA_FLUX_REFUSED_FENCE: i32 = 4;
pub const ORMA_FLUX_REFUSED_GPU_WEDGED: i32 = 5;
pub const ORMA_FLUX_HELD_DROP_NO_SLOT: i32 = 0;
pub const ORMA_FLUX_HELD_DROP_CALLBACK_FAILED: i32 = 1;
pub const ORMA_FLUX_RECORD_CACHE_FULL: i32 = 0;
pub const ORMA_FLUX_RECORD_WRITE_FAILED: i32 = 1;
pub const ORMA_FLUX_RECORD_OVERRUN: i32 = 2;
pub const ORMA_FLUX_ROLE_PUBLISHER: i32 = 0;
pub const ORMA_FLUX_ROLE_SUBSCRIPTION: i32 = 1;
pub const ORMA_FLUX_LANG_CPP: i32 = 0;
pub const ORMA_FLUX_LANG_PYTHON: i32 = 1;
pub const ORMA_FLUX_NO_SLOT: u32 = u32::MAX;
pub const ORMA_FLUX_NO_ENTRY: u32 = u32::MAX;

// Values of `orma_ev_cuda_call.api` (design 20.1).
pub const ORMA_CUDA_LAUNCH: u32 = 0;
pub const ORMA_CUDA_GRAPH_LAUNCH: u32 = 1;
pub const ORMA_CUDA_MEMCPY: u32 = 2;
pub const ORMA_CUDA_MEMCPY_ASYNC: u32 = 3;
pub const ORMA_CUDA_SYNC_STREAM: u32 = 4;
pub const ORMA_CUDA_SYNC_CTX: u32 = 5;
pub const ORMA_CUDA_SYNC_EVENT: u32 = 6;
pub const ORMA_CUDA_ALLOC: u32 = 7;
pub const ORMA_CUDA_FREE: u32 = 8;
pub const ORMA_CUDA_ALLOC_HOST: u32 = 9;
pub const ORMA_CUDA_FREE_HOST: u32 = 10;
pub const ORMA_CUDA_HOST_REGISTER: u32 = 11;
pub const ORMA_CUDA_HOST_UNREGISTER: u32 = 12;
pub const ORMA_CUDA_API_COUNT: u32 = 13;

// `orma_ev_cuda_call.sides`: the memory of `dst` in bits 0-3 and of `src` in bits 4-7, as the
// function's signature says (design 20.1.1).
pub const ORMA_CUDA_UNIFIED: u32 = 0;
pub const ORMA_CUDA_HOST: u32 = 1;
pub const ORMA_CUDA_DEVICE: u32 = 2;
/// Some memory call of the process went by unrecorded, so its range tables are incomplete.
pub const ORMA_CUDA_UNSEEN: u32 = 1 << 8;

// Values of `orma_ev_rmw_call.op` (design 20.13).
pub const ORMA_RMW_CALL_PUBLISH: u32 = 0;
pub const ORMA_RMW_CALL_TAKE: u32 = 1;

// Values of `orma_ev_dds_reader.kind` and `orma_ev_dds_loss.kind` (design 20.15): the object is
// the `DataReaderImpl` or its `DataReaderHistory`. A loss of the reader is
// `update_sample_lost_status`, one of the history `remove_change_sub` of one sample.
pub const ORMA_DDS_READER: u32 = 0;
pub const ORMA_DDS_HISTORY: u32 = 1;

// Values of `orma_ev_dds_endpoint.kind` (design 20.15.4): a Cyclone reader, or the defragmenter
// of a best-effort or a reliable proxy writer.
pub const ORMA_DDS_CYCLONE_READER: u32 = 2;
pub const ORMA_DDS_CYCLONE_BEST_EFFORT: u32 = 3;
pub const ORMA_DDS_CYCLONE_RELIABLE: u32 = 4;

/// `orma_ev_futex_wait.op` of a `futex_waitv` call, whose `uaddr` is the first waiter's.
pub const ORMA_FUTEX_WAITV: u32 = u32::MAX;

/// `len` counts this header, the payload and the strings, rounded up to `ORMA_RECORD_ALIGN`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_record {
    pub event: u16,
    pub len: u16,
    pub flags: u32,
    pub t_mono_ns: u64,
}

/// Precedes a record in an event batch and an `.ormaev` file; not counted in its `len`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_position {
    pub pid: u32,
    pub tid: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_evfile_header {
    pub magic: u64,
    /// `ORMA_SHM_VERSION`.
    pub version: u32,
    pub pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rcl_init {
    pub context: u64,
}

/// Strings: node name, namespace.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rcl_node_init {
    pub node: u64,
    pub rmw_node: u64,
}

/// `gid_len` is the distro's `RMW_GID_STORAGE_SIZE`; the rest of `gid` is zero.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rmw_endpoint_init {
    pub rmw_handle: u64,
    pub gid: [u8; ORMA_GID_MAX],
    pub gid_len: u32,
    pub pad: u32,
}

/// Strings: topic. Also `ORMA_EV_RCL_SUBSCRIPTION_INIT`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rcl_topic_init {
    pub handle: u64,
    pub node: u64,
    pub rmw_handle: u64,
    pub queue_depth: u64,
}

/// `ORMA_EV_RCLCPP_PUBLISH`, `ORMA_EV_RCLCPP_INTRA_PUBLISH`, `ORMA_EV_RCL_PUBLISH`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_publish {
    pub publisher: u64,
    pub message: u64,
    pub stamp: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rmw_publish {
    pub rmw_publisher: u64,
    pub message: u64,
    pub timestamp: i64,
    pub stamp: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rmw_publish_rcl {
    pub message: u64,
    pub stamp: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rclcpp_subscription_init {
    pub subscription_handle: u64,
    pub subscription: u64,
}

/// `ORMA_EV_RCLCPP_{SUBSCRIPTION,SERVICE,TIMER}_CALLBACK_ADDED`: the entity's handle.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_callback_added {
    pub handle: u64,
    pub callback: u64,
}

/// `stamp` is read only when `taken` is 1.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rmw_take {
    pub rmw_subscription: u64,
    pub message: u64,
    pub source_timestamp: i64,
    pub stamp: u64,
    pub taken: u32,
    pub pad: u32,
}

/// `ORMA_EV_RCL_TAKE`, `ORMA_EV_RCLCPP_TAKE`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_take {
    pub message: u64,
}

/// Strings: service name. Also `ORMA_EV_RCL_CLIENT_INIT`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rcl_service_init {
    pub handle: u64,
    pub node: u64,
    pub rmw_handle: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rcl_timer_init {
    pub timer: u64,
    pub period: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rclcpp_timer_link_node {
    pub timer: u64,
    pub node: u64,
}

/// Strings: the function symbol.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rclcpp_callback_register {
    pub callback: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_callback_start {
    pub callback: u64,
    pub is_intra_process: u32,
    pub pad: u32,
}

/// `ORMA_EV_CALLBACK_END`, `ORMA_EV_RCL_TIMER_FINI` (the timer), `ORMA_EV_RCLCPP_EXECUTOR_EXECUTE`
/// (the executable's handle).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_handle {
    pub handle: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rclcpp_executor_wait_for_work {
    pub timeout: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rcl_wait_enter {
    pub wait_set: u64,
    pub timeout: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rcl_wait_exit {
    pub wait_set: u64,
    pub ret: i32,
    pub pad: u32,
}

/// An rclcpp constructor or method: `object` is its `this`, `arg` its object argument (a
/// `shared_ptr`'s first word) or id, 0 when it has none (design 2.1.2).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rclcpp_object {
    pub object: u64,
    pub arg: u64,
}

pub const ORMA_OWNER_SUBSCRIPTION: u32 = 1;
pub const ORMA_OWNER_SERVICE: u32 = 2;
pub const ORMA_OWNER_TIMER: u32 = 3;

/// `object` is what the matching `*_callback_added` event names: the `SubscriptionBase` for a
/// subscription, the rcl handle for a service or timer. `node` is the `rcl_node_t`, 0 when
/// unknown; the record's string is its fully qualified name.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rclcpp_callback_owner {
    pub callback: u64,
    pub object: u64,
    pub handle: u64,
    pub node: u64,
    pub kind: u32,
    pub pad: u32,
}

/// `entity` is the rcl handle of the claimed subscription, timer, service, client, event or guard
/// condition, 0 for work or when unread; `context` and `group` are what the client registered (an
/// rclcpp `CallbackGroup *` as `group`); `entity_type` an `rcl_executor_entity_type_t`. ormad sets
/// `rclcpp` to 1 when the process maps librclcpp.so.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rcl_executor_claim {
    pub executor: u64,
    pub registration: u64,
    pub entity: u64,
    pub context: u64,
    pub group: u64,
    pub entity_type: u32,
    pub rclcpp: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rcl_executor_complete {
    pub executor: u64,
    pub registration: u64,
}

/// `readers` is how many broker readers the message was queued for.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rcl_ipc_publish {
    pub publisher: u64,
    pub message: u64,
    pub source_timestamp: i64,
    pub readers: u64,
}

/// `message` is the `rcl_ipc_message_t *` the reader holds until its release, 0 when the take
/// copied the message out; `data` the message read; `local` 0 for a remote message the rmw queued
/// in the broker.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rcl_ipc_take {
    pub subscription: u64,
    pub message: u64,
    pub data: u64,
    pub source_timestamp: i64,
    pub stamp: u64,
    pub local: u32,
    pub pad: u32,
}

/// `endpoint` is the rcl publisher or subscription; `message` the loan, 0 for a take, whose
/// loan the `rmw_take` names; `ret` the `rcl_ret_t` of a borrow, else 0; `subscription` 1 for a
/// subscription's take or return.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rcl_loan {
    pub endpoint: u64,
    pub message: u64,
    pub ret: i32,
    pub subscription: u32,
}

/// `subscription` is the rcl subscription, `message` the Python message object.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rclpy_take {
    pub subscription: u64,
    pub message: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rclcpp_ipm_insert_sub_id_for_pub {
    pub ipm: u64,
    pub sub_id: u64,
    pub pub_id: u64,
    pub use_take_shared_method: u32,
    pub pad: u32,
}

/// The words at the callback handle's offsets 24, 16, 32, 40 and 8, in that order (design 2.4).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_callback_code {
    pub callback: u64,
    pub words: [u64; 5],
}

/// Strings: topic, read from the rmw handle by a tool that attached late.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rmw_topic {
    pub rmw_handle: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_dds_serialized_size {
    pub size: u64,
}

/// Strings: segment.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_flux_channel_init {
    pub channel: u64,
    pub dev: u64,
    pub ino: u64,
    pub publisher: i32,
    pub slot_count: u32,
    pub slot_size: u32,
    pub stamp_offset: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_flux_claim {
    pub channel: u64,
    pub slot: u32,
    pub result: i32,
    pub loan: i32,
    pub pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_flux_loan {
    pub channel: u64,
    pub slot: u32,
    pub pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_flux_loan_end {
    pub channel: u64,
    pub slot: u32,
    pub result: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_flux_commit {
    pub channel: u64,
    pub ticket: u64,
    pub nbytes: u64,
    pub stamp: u64,
    pub slot: u32,
    pub woke: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_flux_take {
    pub channel: u64,
    pub ticket: u64,
    pub lost: u64,
    pub stamp: u64,
    pub slot: u32,
    pub pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_flux_release {
    pub channel: u64,
    pub ticket: u64,
    pub held: i32,
    pub pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_flux_refused {
    pub channel: u64,
    pub reason: i32,
    pub pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_flux_wait {
    pub executor: u64,
    pub timeout_ns: i64,
    pub sources: u32,
    pub pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_flux_wake {
    pub executor: u64,
    pub result: i32,
    pub entry: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_flux_callback_start {
    pub executor: u64,
    pub endpoint: u64,
    pub entry: u32,
    pub pad: u32,
}

/// Strings: segment.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_flux_callback_end {
    pub executor: u64,
    pub channel: u64,
    pub entry: u32,
    pub delivered: i32,
}

/// Strings: node, key, signpost.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_flux_endpoint_init {
    pub endpoint: u64,
    pub fingerprint: u64,
    pub role: i32,
    pub lang: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_flux_py_gil {
    pub phase: i32,
    pub pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_flux_py_ready {
    pub channel: u64,
    pub ticket: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_flux_record_drop {
    pub channel: u64,
    pub ticket: u64,
    pub count: u32,
    pub reason: i32,
}

/// `result` is the `CUresult` that wedged the GPU.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_flux_gpu_wedged {
    pub result: i32,
    pub pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_flux_held_drop {
    pub channel: u64,
    pub slot: u32,
    pub reason: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_flux_callback_input {
    pub channel: u64,
    pub ticket: u64,
}

/// `writer` is the DDS writer handle or object the call took.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_dds_write {
    pub writer: u64,
    pub duration_ns: u64,
}

/// `handle` is the `rmw_publisher_t` or `rmw_subscription_t` the call took, `ret` its `rmw_ret_t`
/// and `taken` what a take wrote to its `taken` argument (0 for a publish).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rmw_call {
    pub handle: u64,
    pub duration_ns: u64,
    pub op: u32,
    pub ret: i32,
    pub taken: u32,
    pub pad: u32,
}

/// `object` is the `this` of the constructor (design 20.15).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_dds_reader {
    pub object: u64,
    pub kind: u32,
    pub pad: u32,
}

/// `count` samples lost by `object`: the argument of `update_sample_lost_status`, or 1 for a
/// history removal.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_dds_loss {
    pub object: u64,
    pub kind: u32,
    pub count: u32,
}

/// `object` is the defragmenter of a proxy writer, 0 for a reader (design 20.15.4).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_dds_endpoint {
    pub object: u64,
    pub kind: u32,
    pub pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_dds_sample {
    pub object: u64,
    pub seq: u64,
}

/// `depth`, `history`, `reliability` and `durability` are the values of `rmw_qos_profile_t`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rmw_qos {
    pub rmw_handle: u64,
    pub depth: u64,
    pub history: u32,
    pub reliability: u32,
    pub durability: u32,
    pub pad: u32,
}

/// The rmw's source timestamp lies in `[real_ns - duration_ns, real_ns]` (`CLOCK_REALTIME`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rmw_publish_ret {
    pub rmw_publisher: u64,
    pub message: u64,
    pub stamp: u64,
    pub real_ns: i64,
    pub duration_ns: u64,
    pub ret: i32,
    pub pad: u32,
}

/// `publisher_0` and `publisher_1` are the first 16 bytes of the publisher's `rmw_gid_t.data`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_rmw_take_seq {
    pub rmw_subscription: u64,
    pub seq: u64,
    pub publisher_0: u64,
    pub publisher_1: u64,
}

/// `bytes` is the copy size of a memcpy and the size of an alloc or registration, else 0.
/// `result` is the `CUresult`. `dst` and `src` are a copy's addresses; `dst` is also the address
/// an alloc returned or a free, registration or unregistration took (design 20.1.1).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_cuda_call {
    pub duration_ns: u64,
    pub bytes: u64,
    pub api: u32,
    pub result: i32,
    pub dst: u64,
    pub src: u64,
    pub sides: u32,
    pub pad: u32,
}

/// `key` is the address of the span's name, the same at its begin and end. Strings: name, on
/// `ORMA_EV_SPAN_BEGIN` only.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_span {
    pub key: u64,
}

/// `op` is the futex command without its flags; `ret` the system call's return value.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_futex_wait {
    pub uaddr: u64,
    pub duration_ns: u64,
    pub op: u32,
    pub ret: i32,
}

/// The record's position is the thread leaving the CPU.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_sched_switch {
    pub prev_state: i64,
    pub next_tid: u32,
    pub cpu: u32,
}

/// The record's position is the waker; `tid` is the woken thread.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct orma_ev_sched_wakeup {
    pub tid: u32,
    pub target_cpu: u32,
}

const _: () = assert!(size_of::<orma_record>() == 16);
const _: () = assert!(ORMA_EVFILE_MAGIC == u64::from_le_bytes(*b"ORMAEV1\0"));
