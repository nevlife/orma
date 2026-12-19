//! Calls of `librmw_implementation.so`: the rmw publish and take (design 20.13, rmw opt-in), the
//! sequence number of what a take took (20.16.4, loss opt-in) and the actual QoS query of each
//! endpoint librcl makes (20.16.3).

use aya_ebpf::{
    helpers::bpf_probe_read_user,
    macros::{uprobe, uretprobe},
    programs::{ProbeContext, RetProbeContext},
};
use orma_common::{bpf::LOST_UNPAIRED, events::*};

use crate::{emit::*, maps::*};

fn enter(handle: u64, taken: u64, op: u32) -> u32 {
    if streamed(tgid()) {
        let p = RmwPending {
            ns: now(),
            handle,
            taken,
            op,
            pad: 0,
        };
        let _ = RMW_CALLS.insert(tid(), p, 0);
    }
    0
}

fn ret(ctx: &RetProbeContext) -> u32 {
    let ns = now();
    if !mine(ctx) || !streamed(tgid()) {
        return 0;
    }
    let Some(p) = take(&RMW_CALLS) else {
        lost(LOST_UNPAIRED);
        return 0;
    };
    let taken = if p.taken == 0 {
        0
    } else {
        // SAFETY: the kernel checks the user address.
        unsafe { bpf_probe_read_user(p.taken as *const u8) }.unwrap_or(0)
    };
    let ev = orma_ev_rmw_call {
        handle: p.handle,
        duration_ns: ns.saturating_sub(p.ns),
        op: p.op,
        ret: ctx.ret::<i32>(),
        taken: u32::from(taken != 0),
        pad: 0,
    };
    emit(ORMA_EV_RMW_CALL, ns, &ev, []);
    0
}

// rmw_publish(publisher, ros_message, allocation)
#[uprobe]
pub fn rmw_publish_call(ctx: ProbeContext) -> u32 {
    enter(ctx.arg::<u64>(0).unwrap_or(0), 0, ORMA_RMW_CALL_PUBLISH)
}

#[uretprobe]
pub fn rmw_publish_call_ret(ctx: RetProbeContext) -> u32 {
    ret(&ctx)
}

// rmw_take_with_info(subscription, ros_message, bool * taken, message_info, allocation)
#[uprobe]
pub fn rmw_take_call(ctx: ProbeContext) -> u32 {
    enter(
        ctx.arg::<u64>(0).unwrap_or(0),
        ctx.arg::<u64>(2).unwrap_or(0),
        ORMA_RMW_CALL_TAKE,
    )
}

#[uretprobe]
pub fn rmw_take_call_ret(ctx: RetProbeContext) -> u32 {
    ret(&ctx)
}

// rmw_publisher_get_actual_qos(publisher, qos), rmw_subscription_get_actual_qos(subscription, qos)
#[uprobe]
pub fn rmw_qos(ctx: ProbeContext) -> u32 {
    if mine(&ctx) {
        let call = [
            ctx.arg::<u64>(0).unwrap_or(0),
            ctx.arg::<u64>(1).unwrap_or(0),
        ];
        let _ = QOS_CALLS.insert(tid(), call, 0);
    }
    0
}

#[uretprobe]
pub fn rmw_qos_ret(ctx: RetProbeContext) -> u32 {
    let Some([rmw_handle, qos]) = take(&QOS_CALLS) else {
        return 0;
    };
    if ctx.ret::<i32>() != 0 {
        return 0;
    }
    // rmw_qos_profile_t: history, depth, reliability, durability at 0, 8, 16, 20.
    // SAFETY: the kernel checks the user address.
    let Ok([history, _, depth, depth_high, reliability, durability]) =
        (unsafe { bpf_probe_read_user(qos as *const [u32; 6]) })
    else {
        return 0;
    };
    let ev = orma_ev_rmw_qos {
        rmw_handle,
        depth: u64::from(depth) | u64::from(depth_high) << 32,
        history,
        reliability,
        durability,
        pad: 0,
    };
    emit(ORMA_EV_RMW_QOS, now(), &ev, []);
    0
}

// rmw_take_with_info(subscription, ros_message, bool * taken, message_info, allocation)
#[uprobe]
pub fn rmw_take_seq(ctx: ProbeContext) -> u32 {
    if streamed(tgid()) {
        let call = [
            ctx.arg::<u64>(0).unwrap_or(0),
            ctx.arg::<u64>(2).unwrap_or(0),
            ctx.arg::<u64>(3).unwrap_or(0),
        ];
        let _ = TAKE_CALLS.insert(tid(), call, 0);
    }
    0
}

#[uretprobe]
pub fn rmw_take_seq_ret(ctx: RetProbeContext) -> u32 {
    if !mine(&ctx) || !streamed(tgid()) {
        return 0;
    }
    let Some([rmw_subscription, taken, info]) = take(&TAKE_CALLS) else {
        lost(LOST_UNPAIRED);
        return 0;
    };
    // SAFETY: the kernel checks the user address.
    let taken = unsafe { bpf_probe_read_user(taken as *const u8) }.unwrap_or(0);
    if ctx.ret::<i32>() != 0 || taken == 0 {
        return 0;
    }
    // rmw_message_info_t: publication_sequence_number at 16, publisher_gid.data at 40.
    // SAFETY: as above.
    let Ok([seq, _, _, publisher_0, publisher_1]) =
        (unsafe { bpf_probe_read_user((info + 16) as *const [u64; 5]) })
    else {
        return 0;
    };
    // Not given: 0 as librcl passed it in, or the rmw's unsupported.
    if seq == 0 || seq == u64::MAX {
        return 0;
    }
    let ev = orma_ev_rmw_take_seq {
        rmw_subscription,
        seq,
        publisher_0,
        publisher_1,
    };
    emit(ORMA_EV_RMW_TAKE_SEQ, now(), &ev, []);
    0
}
