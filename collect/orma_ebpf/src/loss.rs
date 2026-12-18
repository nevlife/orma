//! DDS reader losses (design 20.15, loss opt-in). Fast DDS: the constructors of a reader and its
//! history, which name them for the rmw subscription the thread creates next, and the two calls
//! where samples go before the application takes them. Cyclone DDS (20.15.4): a reader and a
//! proxy writer's defragmenter with their topics, and each sample the defragmenter completes.

use aya_ebpf::{
    macros::{uprobe, uretprobe},
    programs::{ProbeContext, RetProbeContext},
};
use orma_common::{bpf::LOST_UNPAIRED, events::*};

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

fn endpoint(object: u64, kind: u32, topic: u64) {
    let ev = orma_ev_dds_endpoint {
        object,
        kind,
        pad: 0,
    };
    emit(ORMA_EV_DDS_ENDPOINT, now(), &ev, [topic]);
}

// ddsi_new_reader(rd_out, guid, group_guid, pp, topic_name, type, qos, rhc, status_cb, arg)
#[uprobe]
pub fn cyclone_reader_new(ctx: ProbeContext) -> u32 {
    if mine(&ctx) {
        endpoint(0, ORMA_DDS_CYCLONE_READER, ctx.arg::<u64>(4).unwrap_or(0));
    }
    0
}

/// The topic name of a `ddsi_plist_t`: after its present and aliased words, the `dds_qos_t`'s.
const PLIST_TOPIC_NAME: u64 = 32;

// ddsi_new_proxy_writer(gv, ppguid, guid, as, plist, dqueue, evq, timestamp, seq)
#[uprobe]
pub fn cyclone_proxy_writer_new(ctx: ProbeContext) -> u32 {
    if mine(&ctx) {
        let topic = read_u64(ctx.arg::<u64>(4).unwrap_or(0) + PLIST_TOPIC_NAME);
        let _ = CYCLONE_TOPICS.insert(tid(), topic, 0);
    }
    0
}

#[uretprobe]
pub fn cyclone_proxy_writer_new_ret(ctx: RetProbeContext) -> u32 {
    if mine(&ctx) {
        let _ = CYCLONE_TOPICS.remove(tid());
    }
    0
}

// nn_defrag_new(logcfg, drop_mode, max_samples); drop mode 0 is a best-effort writer's.
#[uprobe]
pub fn cyclone_defrag_new(ctx: ProbeContext) -> u32 {
    if !mine(&ctx) {
        return 0;
    }
    // SAFETY: the entry is this thread's own.
    let Some(topic) = (unsafe { CYCLONE_TOPICS.get(tid()) }).copied() else {
        return 0;
    };
    let kind = if ctx.arg::<u32>(1).unwrap_or(0) == 0 {
        ORMA_DDS_CYCLONE_BEST_EFFORT
    } else {
        ORMA_DDS_CYCLONE_RELIABLE
    };
    let p = Pending {
        ns: 0,
        arg: topic,
        kind,
        pad: 0,
    };
    let _ = CYCLONE_CALLS.insert(tid(), p, 0);
    0
}

#[uretprobe]
pub fn cyclone_defrag_new_ret(ctx: RetProbeContext) -> u32 {
    if !mine(&ctx) {
        return 0;
    }
    let defrag = ctx.ret::<u64>();
    if let Some(p) = take(&CYCLONE_CALLS)
        && defrag != 0
    {
        endpoint(defrag, p.kind, p.arg);
    }
    0
}

// nn_defrag_rsample(defrag, rdata, sampleinfo); the sample info opens with the sequence number.
#[uprobe]
pub fn cyclone_sample(ctx: ProbeContext) -> u32 {
    if mine(&ctx) && streamed(tgid()) {
        let p = Pending {
            ns: read_u64(ctx.arg::<u64>(2).unwrap_or(0)),
            arg: ctx.arg::<u64>(0).unwrap_or(0),
            kind: 0,
            pad: 0,
        };
        let _ = CYCLONE_CALLS.insert(tid(), p, 0);
    }
    0
}

// A null result: the fragment completed no sample.
#[uretprobe]
pub fn cyclone_sample_ret(ctx: RetProbeContext) -> u32 {
    if !mine(&ctx) || !streamed(tgid()) {
        return 0;
    }
    let Some(p) = take(&CYCLONE_CALLS) else {
        crate::maps::lost(LOST_UNPAIRED);
        return 0;
    };
    if ctx.ret::<u64>() != 0 {
        let ev = orma_ev_dds_sample {
            object: p.arg,
            seq: p.ns,
        };
        emit(ORMA_EV_DDS_SAMPLE, now(), &ev, []);
    }
    0
}
