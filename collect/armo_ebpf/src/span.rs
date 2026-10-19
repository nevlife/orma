//! The empty functions of libarmo_span.so: `armo_span_begin` and `armo_span_end` (design 20.5),
//! whose argument, a name of static lifetime, keys the span by its address, and the causes
//! (design 21).

use armo_common::events::*;
use aya_ebpf::{macros::uprobe, programs::ProbeContext};

use crate::{emit::*, maps::*};

// void armo_span_begin(const char * name)
#[uprobe]
pub fn span_begin(ctx: ProbeContext) -> u32 {
    let ns = now();
    if streamed(tgid()) {
        let name = ctx.arg::<u64>(0).unwrap_or(0);
        emit(ARMO_EV_SPAN_BEGIN, ns, &armo_ev_span { key: name }, [name]);
    }
    0
}

// void armo_span_end(const char * name)
#[uprobe]
pub fn span_end(ctx: ProbeContext) -> u32 {
    let ns = now();
    if streamed(tgid()) {
        let key = ctx.arg::<u64>(0).unwrap_or(0);
        emit(ARMO_EV_SPAN_END, ns, &armo_ev_span { key }, []);
    }
    0
}

// void armo_cause(const void * out, const void * in)
#[uprobe]
pub fn cause(ctx: ProbeContext) -> u32 {
    let ns = now();
    if streamed(tgid()) {
        let out = ctx.arg::<u64>(0).unwrap_or(0);
        let input = ctx.arg::<u64>(1).unwrap_or(0);
        emit(ARMO_EV_CAUSE, ns, &armo_ev_cause { out, input }, []);
    }
    0
}

// void armo_cause_take_key(const void * key)
#[uprobe]
pub fn cause_take_key(ctx: ProbeContext) -> u32 {
    let ns = now();
    if streamed(tgid()) {
        let key = ctx.arg::<u64>(0).unwrap_or(0);
        emit(ARMO_EV_CAUSE_TAKE_KEY, ns, &armo_ev_cause_key { key }, []);
    }
    0
}

// void armo_cause_publish_key(const void * key)
#[uprobe]
pub fn cause_publish_key(ctx: ProbeContext) -> u32 {
    let ns = now();
    if streamed(tgid()) {
        let key = ctx.arg::<u64>(0).unwrap_or(0);
        emit(
            ARMO_EV_CAUSE_PUBLISH_KEY,
            ns,
            &armo_ev_cause_key { key },
            [],
        );
    }
    0
}
