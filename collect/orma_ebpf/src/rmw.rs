//! The rmw publish and take calls of `librmw_implementation.so` (design 20.13, rmw opt-in).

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
