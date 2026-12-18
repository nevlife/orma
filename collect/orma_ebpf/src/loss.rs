//! Fast DDS reader losses (design 20.15, loss opt-in): the constructors of a reader and its
//! history, which name them for the rmw subscription the thread creates next, and the two calls
//! where samples go before the application takes them.

use aya_ebpf::{macros::uprobe, programs::ProbeContext};
use orma_common::events::*;

use crate::{emit::*, maps::*};

fn made(ctx: &ProbeContext, kind: u32) -> u32 {
    if mine(ctx) {
        let ev = orma_ev_dds_reader {
            object: ctx.arg::<u64>(0).unwrap_or(0),
            kind,
            pad: 0,
        };
        emit(ORMA_EV_DDS_READER, now(), &ev, []);
    }
    0
}

fn lost(ctx: &ProbeContext, kind: u32, count: u32) -> u32 {
    if count > 0 && mine(ctx) && streamed(tgid()) {
        let ev = orma_ev_dds_loss {
            object: ctx.arg::<u64>(0).unwrap_or(0),
            kind,
            count,
        };
        emit(ORMA_EV_DDS_LOSS, now(), &ev, []);
    }
    0
}

// DataReaderImpl::DataReaderImpl(this, subscriber, type, topic, qos, listener, payload_pool)
#[uprobe]
pub fn fastdds_reader_new(ctx: ProbeContext) -> u32 {
    made(&ctx, ORMA_DDS_READER)
}

// DataReaderHistory::DataReaderHistory(this, type, topic, qos)
#[uprobe]
pub fn fastdds_history_new(ctx: ProbeContext) -> u32 {
    made(&ctx, ORMA_DDS_HISTORY)
}

// DataReaderImpl::update_sample_lost_status(this, int32_t sample_lost_since_last_update)
#[uprobe]
pub fn fastdds_sample_lost(ctx: ProbeContext) -> u32 {
    let n = ctx.arg::<i32>(1).unwrap_or(0);
    lost(&ctx, ORMA_DDS_READER, u32::try_from(n).unwrap_or(0))
}

// DataReaderHistory::remove_change_sub(this, CacheChange_t *), the one-argument overload
#[uprobe]
pub fn fastdds_history_remove(ctx: ProbeContext) -> u32 {
    lost(&ctx, ORMA_DDS_HISTORY, 1)
}
