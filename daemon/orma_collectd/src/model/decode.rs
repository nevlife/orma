use orma_common::events::*;
use orma_proto::msg::{Durability, History, Method, Qos, Reliability};
use orma_proto::records::Record;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Added {
    Sub,
    Service,
    Timer,
}

/// The events the model uses, with what it reads of each.
#[derive(Clone, Debug)]
pub enum E {
    NodeInit {
        node: u64,
        name: String,
        ns: String,
    },
    PublisherInit {
        handle: u64,
        node: u64,
        rmw: u64,
        topic: String,
    },
    SubscriptionInit {
        handle: u64,
        node: u64,
        rmw: u64,
        topic: String,
    },
    RmwTopic {
        rmw: u64,
        topic: String,
    },
    RclcppSubscriptionInit {
        rcl: u64,
        rclcpp: u64,
    },
    ServiceInit {
        handle: u64,
        node: u64,
        name: String,
    },
    ClientInit,
    TimerInit {
        timer: u64,
        period: i64,
    },
    TimerLinkNode {
        timer: u64,
        node: u64,
    },
    TimerFini {
        timer: u64,
    },
    CallbackAdded {
        what: Added,
        handle: u64,
        callback: u64,
    },
    CallbackRegister {
        callback: u64,
        symbol: String,
    },
    CallbackOwner {
        what: Added,
        callback: u64,
        object: u64,
        handle: u64,
        node: u64,
        fqn: String,
    },
    CallbackCode {
        words: [u64; 6],
    },
    GroupAddSubscription {
        group: u64,
        rclcpp: u64,
    },
    GroupAddTimer {
        group: u64,
    },
    CallbackStart {
        callback: u64,
        intra: bool,
    },
    CallbackEnd {
        callback: u64,
    },
    RclcppExecutor,
    RclcppPublish,
    RclPublish {
        publisher: u64,
        stamp: u64,
    },
    IntraPublish {
        publisher: u64,
        stamp: u64,
    },
    RmwPublish {
        rmw: u64,
        timestamp: i64,
        stamp: u64,
    },
    RmwPublishRcl,
    /// The return of librcl's publish call; the rmw's source timestamp of the message lies in
    /// `real` (`CLOCK_REALTIME`, design 20.18.1).
    RmwPublishRet {
        rmw: u64,
        stamp: u64,
        real: (i64, i64),
        duration: u64,
        ok: bool,
    },
    RmwTake {
        rmw: u64,
        message: u64,
        source_timestamp: i64,
        stamp: u64,
    },
    /// The broker's own readers got a message (docs/instrumentation.md 2.13).
    IpcPublish {
        publisher: u64,
        source_timestamp: i64,
    },
    IpcTake {
        subscription: u64,
        message: u64,
        source_timestamp: i64,
        stamp: u64,
        local: bool,
    },
    IpcRelease {
        message: u64,
    },
    LoanBorrow {
        publisher: u64,
        message: u64,
    },
    LoanPublish {
        message: u64,
    },
    LoanTake,
    LoanReturn {
        message: u64,
        subscription: bool,
    },
    ShmPayload,
    PyConverted,
    PyPublish,
    DdsSize {
        size: u64,
    },
    WaitEnter {
        wait_set: u64,
    },
    WaitExit {
        wait_set: u64,
    },
    ChannelInit {
        channel: u64,
        dev: u64,
        ino: u64,
        publisher: bool,
        segment: String,
    },
    Claim {
        channel: u64,
        result: i32,
    },
    LoanEnd {
        channel: u64,
        result: i32,
    },
    Commit {
        channel: u64,
        ticket: u64,
        nbytes: u64,
        stamp: u64,
    },
    Take {
        channel: u64,
        ticket: u64,
        lost: u64,
        stamp: u64,
    },
    FluxWait {
        executor: u64,
    },
    FluxWake {
        executor: u64,
    },
    FluxStart {
        executor: u64,
        entry: u32,
        endpoint: u64,
    },
    FluxEnd {
        executor: u64,
        entry: u32,
        delivered: bool,
        channel: u64,
        segment: String,
    },
    EndpointInit {
        endpoint: u64,
        fingerprint: u64,
        publisher: bool,
        node: String,
        key: String,
        signpost: String,
    },
    RecordDrop {
        channel: u64,
        count: u32,
    },
    GpuWedged {
        result: i32,
    },
    HeldDrop {
        channel: u64,
        reason: i32,
    },
    CallbackInput {
        channel: u64,
        ticket: u64,
    },
    SchedSwitch {
        next_tid: u32,
        cpu: u32,
    },
    SchedWakeup {
        tid: u32,
    },
    DdsWrite {
        duration: u64,
    },
    RmwCall {
        handle: u64,
        duration: u64,
        take: bool,
        taken: bool,
    },
    /// A Fast DDS reader (`history` false) or its history was made (design 20.15).
    DdsReader {
        object: u64,
    },
    DdsLoss {
        object: u64,
        history: bool,
        count: u64,
    },
    /// A Cyclone reader, or a proxy writer's defragmenter, with its DDS topic (design 20.15.4).
    DdsEndpoint {
        object: u64,
        kind: u32,
        topic: String,
    },
    RmwTakeSeq {
        rmw: u64,
        seq: u64,
        publisher: [u64; 2],
    },
    RmwQos {
        rmw: u64,
        qos: Qos,
    },
    DdsSample {
        object: u64,
        seq: u64,
    },
    CudaCall(orma_ev_cuda_call),
    SpanBegin {
        key: u64,
        name: String,
    },
    SpanEnd {
        key: u64,
    },
    FutexWait {
        duration: u64,
    },
}

#[derive(Clone, Debug)]
pub struct Ev {
    pub pid: u32,
    pub tid: u32,
    pub t: u64,
    pub method: Method,
    pub e: E,
}

fn text(s: Option<&[u8]>) -> String {
    String::from_utf8_lossy(s.unwrap_or_default()).into_owned()
}

/// `None` for an event the model does not use.
pub fn decode(r: &Record<'_>) -> Option<E> {
    let mut s = r.strings();
    let mut next = || text(s.next());
    Some(match r.header.event {
        ORMA_EV_RCL_NODE_INIT => {
            let p: orma_ev_rcl_node_init = r.payload();
            E::NodeInit {
                node: p.node,
                name: next(),
                ns: next(),
            }
        }
        ORMA_EV_RCL_PUBLISHER_INIT | ORMA_EV_RCL_SUBSCRIPTION_INIT => {
            let p: orma_ev_rcl_topic_init = r.payload();
            let (handle, node, rmw, topic) = (p.handle, p.node, p.rmw_handle, next());
            if r.header.event == ORMA_EV_RCL_PUBLISHER_INIT {
                E::PublisherInit {
                    handle,
                    node,
                    rmw,
                    topic,
                }
            } else {
                E::SubscriptionInit {
                    handle,
                    node,
                    rmw,
                    topic,
                }
            }
        }
        ORMA_EV_RMW_SUBSCRIPTION_TOPIC | ORMA_EV_RMW_PUBLISHER_TOPIC => {
            let p: orma_ev_rmw_topic = r.payload();
            E::RmwTopic {
                rmw: p.rmw_handle,
                topic: next(),
            }
        }
        ORMA_EV_RCLCPP_SUBSCRIPTION_INIT => {
            let p: orma_ev_rclcpp_subscription_init = r.payload();
            E::RclcppSubscriptionInit {
                rcl: p.subscription_handle,
                rclcpp: p.subscription,
            }
        }
        ORMA_EV_RCL_SERVICE_INIT => {
            let p: orma_ev_rcl_service_init = r.payload();
            E::ServiceInit {
                handle: p.handle,
                node: p.node,
                name: next(),
            }
        }
        ORMA_EV_RCL_CLIENT_INIT => E::ClientInit,
        ORMA_EV_RCL_TIMER_INIT => {
            let p: orma_ev_rcl_timer_init = r.payload();
            E::TimerInit {
                timer: p.timer,
                period: p.period,
            }
        }
        ORMA_EV_RCLCPP_TIMER_LINK_NODE => {
            let p: orma_ev_rclcpp_timer_link_node = r.payload();
            E::TimerLinkNode {
                timer: p.timer,
                node: p.node,
            }
        }
        ORMA_EV_RCL_TIMER_FINI => E::TimerFini {
            timer: r.payload::<orma_ev_handle>().handle,
        },
        ORMA_EV_RCLCPP_SUBSCRIPTION_CALLBACK_ADDED
        | ORMA_EV_RCLCPP_SERVICE_CALLBACK_ADDED
        | ORMA_EV_RCLCPP_TIMER_CALLBACK_ADDED => {
            let p: orma_ev_callback_added = r.payload();
            E::CallbackAdded {
                what: match r.header.event {
                    ORMA_EV_RCLCPP_SUBSCRIPTION_CALLBACK_ADDED => Added::Sub,
                    ORMA_EV_RCLCPP_SERVICE_CALLBACK_ADDED => Added::Service,
                    _ => Added::Timer,
                },
                handle: p.handle,
                callback: p.callback,
            }
        }
        ORMA_EV_RCLCPP_CALLBACK_REGISTER => E::CallbackRegister {
            callback: r.payload::<orma_ev_rclcpp_callback_register>().callback,
            symbol: next(),
        },
        ORMA_EV_RCLCPP_CALLBACK_OWNER => {
            let p: orma_ev_rclcpp_callback_owner = r.payload();
            E::CallbackOwner {
                what: match p.kind {
                    ORMA_OWNER_SUBSCRIPTION => Added::Sub,
                    ORMA_OWNER_SERVICE => Added::Service,
                    ORMA_OWNER_TIMER => Added::Timer,
                    _ => return None,
                },
                callback: p.callback,
                object: p.object,
                handle: p.handle,
                node: p.node,
                fqn: next(),
            }
        }
        ORMA_EV_CALLBACK_CODE => {
            let p: orma_ev_callback_code = r.payload();
            let mut words = [p.callback; 6];
            words[1..].copy_from_slice(&p.words);
            E::CallbackCode { words }
        }
        ORMA_EV_RCLCPP_GROUP_ADD_SUBSCRIPTION => {
            let p: orma_ev_rclcpp_object = r.payload();
            E::GroupAddSubscription {
                group: p.object,
                rclcpp: p.arg,
            }
        }
        ORMA_EV_RCLCPP_GROUP_ADD_TIMER => E::GroupAddTimer {
            group: r.payload::<orma_ev_rclcpp_object>().object,
        },
        ORMA_EV_CALLBACK_START => {
            let p: orma_ev_callback_start = r.payload();
            E::CallbackStart {
                callback: p.callback,
                intra: p.is_intra_process != 0,
            }
        }
        ORMA_EV_CALLBACK_END => E::CallbackEnd {
            callback: r.payload::<orma_ev_handle>().handle,
        },
        ORMA_EV_RCLCPP_EXECUTOR_GET_NEXT_READY
        | ORMA_EV_RCLCPP_EXECUTOR_WAIT_FOR_WORK
        | ORMA_EV_RCLCPP_EXECUTOR_EXECUTE => E::RclcppExecutor,
        // The core's claim is the execute of an rclcpp client; an rclpy one has no such event.
        ORMA_EV_RCL_EXECUTOR_CLAIM => {
            if r.payload::<orma_ev_rcl_executor_claim>().rclcpp == 0 {
                return None;
            }
            E::RclcppExecutor
        }
        ORMA_EV_RCLCPP_PUBLISH => E::RclcppPublish,
        ORMA_EV_RCL_PUBLISH | ORMA_EV_RCLCPP_INTRA_PUBLISH => {
            let p: orma_ev_publish = r.payload();
            if r.header.event == ORMA_EV_RCL_PUBLISH {
                E::RclPublish {
                    publisher: p.publisher,
                    stamp: p.stamp,
                }
            } else {
                E::IntraPublish {
                    publisher: p.publisher,
                    stamp: p.stamp,
                }
            }
        }
        ORMA_EV_RMW_PUBLISH => {
            let p: orma_ev_rmw_publish = r.payload();
            E::RmwPublish {
                rmw: p.rmw_publisher,
                timestamp: p.timestamp,
                stamp: p.stamp,
            }
        }
        ORMA_EV_RMW_PUBLISH_RCL => E::RmwPublishRcl,
        ORMA_EV_RMW_PUBLISH_RET => {
            let p: orma_ev_rmw_publish_ret = r.payload();
            let span = i64::try_from(p.duration_ns).unwrap_or(i64::MAX);
            E::RmwPublishRet {
                rmw: p.rmw_publisher,
                stamp: p.stamp,
                real: (p.real_ns.saturating_sub(span), p.real_ns),
                duration: p.duration_ns,
                ok: p.ret == 0,
            }
        }
        ORMA_EV_RMW_TAKE => {
            let p: orma_ev_rmw_take = r.payload();
            if p.taken == 0 {
                return None;
            }
            E::RmwTake {
                rmw: p.rmw_subscription,
                message: p.message,
                source_timestamp: p.source_timestamp,
                stamp: p.stamp,
            }
        }
        ORMA_EV_RCL_IPC_PUBLISH => {
            let p: orma_ev_rcl_ipc_publish = r.payload();
            E::IpcPublish {
                publisher: p.publisher,
                source_timestamp: p.source_timestamp,
            }
        }
        ORMA_EV_RCL_IPC_TAKE => {
            let p: orma_ev_rcl_ipc_take = r.payload();
            E::IpcTake {
                subscription: p.subscription,
                message: p.message,
                source_timestamp: p.source_timestamp,
                stamp: p.stamp,
                local: p.local != 0,
            }
        }
        ORMA_EV_RCL_IPC_RELEASE => E::IpcRelease {
            message: r.payload::<orma_ev_handle>().handle,
        },
        ORMA_EV_RCL_LOAN_BORROW => {
            let p: orma_ev_rcl_loan = r.payload();
            if p.ret != 0 || p.message == 0 {
                return None;
            }
            E::LoanBorrow {
                publisher: p.endpoint,
                message: p.message,
            }
        }
        ORMA_EV_RCL_LOAN_PUBLISH => {
            let p: orma_ev_rcl_loan = r.payload();
            E::LoanPublish { message: p.message }
        }
        ORMA_EV_RCL_LOAN_TAKE => E::LoanTake,
        ORMA_EV_RMW_LOAN_RETURN => {
            let p: orma_ev_rcl_loan = r.payload();
            E::LoanReturn {
                message: p.message,
                subscription: p.subscription != 0,
            }
        }
        ORMA_EV_ZENOH_SHM_PAYLOAD => E::ShmPayload,
        ORMA_EV_RCLPY_TAKE_CONVERTED => E::PyConverted,
        ORMA_EV_RCLPY_PUBLISH_ENTER => E::PyPublish,
        ORMA_EV_DDS_SERIALIZED_SIZE => E::DdsSize {
            size: r.payload::<orma_ev_dds_serialized_size>().size,
        },
        ORMA_EV_RCL_WAIT_ENTER => E::WaitEnter {
            wait_set: r.payload::<orma_ev_rcl_wait_enter>().wait_set,
        },
        ORMA_EV_RCL_WAIT_EXIT => E::WaitExit {
            wait_set: r.payload::<orma_ev_rcl_wait_exit>().wait_set,
        },
        ORMA_EV_FLUX_CHANNEL_INIT => {
            let p: orma_ev_flux_channel_init = r.payload();
            E::ChannelInit {
                channel: p.channel,
                dev: p.dev,
                ino: p.ino,
                publisher: p.publisher != 0,
                segment: next(),
            }
        }
        ORMA_EV_FLUX_CLAIM => {
            let p: orma_ev_flux_claim = r.payload();
            E::Claim {
                channel: p.channel,
                result: p.result,
            }
        }
        ORMA_EV_FLUX_LOAN_END => {
            let p: orma_ev_flux_loan_end = r.payload();
            E::LoanEnd {
                channel: p.channel,
                result: p.result,
            }
        }
        ORMA_EV_FLUX_COMMIT => {
            let p: orma_ev_flux_commit = r.payload();
            E::Commit {
                channel: p.channel,
                ticket: p.ticket,
                nbytes: p.nbytes,
                stamp: p.stamp,
            }
        }
        ORMA_EV_FLUX_TAKE => {
            let p: orma_ev_flux_take = r.payload();
            E::Take {
                channel: p.channel,
                ticket: p.ticket,
                lost: p.lost,
                stamp: p.stamp,
            }
        }
        ORMA_EV_FLUX_WAIT => E::FluxWait {
            executor: r.payload::<orma_ev_flux_wait>().executor,
        },
        ORMA_EV_FLUX_WAKE => E::FluxWake {
            executor: r.payload::<orma_ev_flux_wake>().executor,
        },
        ORMA_EV_FLUX_CALLBACK_START => {
            let p: orma_ev_flux_callback_start = r.payload();
            E::FluxStart {
                executor: p.executor,
                entry: p.entry,
                endpoint: p.endpoint,
            }
        }
        ORMA_EV_FLUX_CALLBACK_END => {
            let p: orma_ev_flux_callback_end = r.payload();
            E::FluxEnd {
                executor: p.executor,
                entry: p.entry,
                delivered: p.delivered != 0,
                channel: p.channel,
                segment: next(),
            }
        }
        ORMA_EV_FLUX_ENDPOINT_INIT => {
            let p: orma_ev_flux_endpoint_init = r.payload();
            E::EndpointInit {
                endpoint: p.endpoint,
                fingerprint: p.fingerprint,
                publisher: p.role == ORMA_FLUX_ROLE_PUBLISHER,
                node: next(),
                key: next(),
                signpost: next(),
            }
        }
        ORMA_EV_FLUX_RECORD_DROP => {
            let p: orma_ev_flux_record_drop = r.payload();
            E::RecordDrop {
                channel: p.channel,
                count: p.count,
            }
        }
        ORMA_EV_FLUX_GPU_WEDGED => E::GpuWedged {
            result: r.payload::<orma_ev_flux_gpu_wedged>().result,
        },
        ORMA_EV_FLUX_HELD_DROP => {
            let p: orma_ev_flux_held_drop = r.payload();
            E::HeldDrop {
                channel: p.channel,
                reason: p.reason,
            }
        }
        ORMA_EV_FLUX_CALLBACK_INPUT => {
            let p: orma_ev_flux_callback_input = r.payload();
            E::CallbackInput {
                channel: p.channel,
                ticket: p.ticket,
            }
        }
        ORMA_EV_SCHED_SWITCH => {
            let p: orma_ev_sched_switch = r.payload();
            E::SchedSwitch {
                next_tid: p.next_tid,
                cpu: p.cpu,
            }
        }
        ORMA_EV_SCHED_WAKEUP => E::SchedWakeup {
            tid: r.payload::<orma_ev_sched_wakeup>().tid,
        },
        ORMA_EV_DDS_WRITE => E::DdsWrite {
            duration: r.payload::<orma_ev_dds_write>().duration_ns,
        },
        ORMA_EV_CUDA_CALL => E::CudaCall(r.payload()),
        ORMA_EV_DDS_READER => {
            let d = r.payload::<orma_ev_dds_reader>();
            E::DdsReader { object: d.object }
        }
        ORMA_EV_DDS_LOSS => {
            let d = r.payload::<orma_ev_dds_loss>();
            E::DdsLoss {
                object: d.object,
                history: d.kind == ORMA_DDS_HISTORY,
                count: u64::from(d.count),
            }
        }
        ORMA_EV_DDS_ENDPOINT => {
            let d = r.payload::<orma_ev_dds_endpoint>();
            E::DdsEndpoint {
                object: d.object,
                kind: d.kind,
                topic: next(),
            }
        }
        ORMA_EV_RMW_TAKE_SEQ => {
            let s = r.payload::<orma_ev_rmw_take_seq>();
            E::RmwTakeSeq {
                rmw: s.rmw_subscription,
                seq: s.seq,
                publisher: [s.publisher_0, s.publisher_1],
            }
        }
        ORMA_EV_RMW_QOS => {
            let q = r.payload::<orma_ev_rmw_qos>();
            E::RmwQos {
                rmw: q.rmw_handle,
                qos: qos(&q),
            }
        }
        ORMA_EV_DDS_SAMPLE => {
            let d = r.payload::<orma_ev_dds_sample>();
            E::DdsSample {
                object: d.object,
                seq: d.seq,
            }
        }
        ORMA_EV_RMW_CALL => {
            let c = r.payload::<orma_ev_rmw_call>();
            E::RmwCall {
                handle: c.handle,
                duration: c.duration_ns,
                take: c.op == ORMA_RMW_CALL_TAKE,
                taken: c.taken != 0,
            }
        }
        ORMA_EV_SPAN_BEGIN => E::SpanBegin {
            key: r.payload::<orma_ev_span>().key,
            name: next(),
        },
        ORMA_EV_SPAN_END => E::SpanEnd {
            key: r.payload::<orma_ev_span>().key,
        },
        ORMA_EV_FUTEX_WAIT => E::FutexWait {
            duration: r.payload::<orma_ev_futex_wait>().duration_ns,
        },
        _ => return None,
    })
}

/// By the values of `rmw/types.h`.
fn qos(q: &orma_ev_rmw_qos) -> Qos {
    Qos {
        history: match q.history {
            0 => History::SystemDefault,
            1 => History::KeepLast,
            2 => History::KeepAll,
            _ => History::Unknown,
        },
        depth: q.depth,
        reliability: match q.reliability {
            0 => Reliability::SystemDefault,
            1 => Reliability::Reliable,
            2 => Reliability::BestEffort,
            4 => Reliability::BestAvailable,
            _ => Reliability::Unknown,
        },
        durability: match q.durability {
            0 => Durability::SystemDefault,
            1 => Durability::TransientLocal,
            2 => Durability::Volatile,
            4 => Durability::BestAvailable,
            _ => Durability::Unknown,
        },
    }
}
