//! CUDA driver API calls in libcuda.so (design 20.1, 20.1.1). Each group of functions has an
//! entry program that knows its `api`, where its byte count and addresses are and their memory;
//! `cuda_ret`, attached to every one, writes the record when the call returns.

use aya_ebpf::{
    macros::{uprobe, uretprobe},
    programs::{ProbeContext, RetProbeContext},
};
use orma_common::{bpf::LOST_UNPAIRED, events::*};

use crate::{emit::*, maps::*};

/// `WidthInBytes` and `Height` of `CUDA_MEMCPY2D`, and `Depth` of `CUDA_MEMCPY3D` (cuda.h of
/// CUDA 13.2; unchanged since the `_v2` structs of CUDA 3.2).
const MEMCPY2D_WIDTH: u64 = 112;
const MEMCPY3D_WIDTH: u64 = 176;
/// `srcMemoryType` and `dstMemoryType` of the two descriptors, each followed by the side's
/// `Host` and `Device` fields.
const MEMCPY2D_SRC: u64 = 16;
const MEMCPY2D_DST: u64 = 72;
const MEMCPY3D_SRC: u64 = 32;
const MEMCPY3D_DST: u64 = 120;

const fn sides(dst: u32, src: u32) -> u32 {
    dst | src << 4
}
const UU: u32 = sides(ORMA_CUDA_UNIFIED, ORMA_CUDA_UNIFIED);
const DD: u32 = sides(ORMA_CUDA_DEVICE, ORMA_CUDA_DEVICE);
const DH: u32 = sides(ORMA_CUDA_DEVICE, ORMA_CUDA_HOST);
const HD: u32 = sides(ORMA_CUDA_HOST, ORMA_CUDA_DEVICE);

fn arg(ctx: &ProbeContext, n: usize) -> u64 {
    ctx.arg::<u64>(n).unwrap_or(0)
}

/// A call's record but its duration and result. `out` is where an alloc writes its address.
fn enter(api: u32, bytes: u64, dst: u64, src: u64, sides: u32, out: u64) -> u32 {
    if streamed(tgid()) {
        let p = CudaPending {
            ns: now(),
            bytes,
            dst,
            src,
            out,
            api,
            sides,
        };
        let _ = CUDA_CALLS.insert(tid(), p, 0);
    }
    0
}

fn call(api: u32, bytes: u64) -> u32 {
    enter(api, bytes, 0, 0, 0, 0)
}

fn copy(api: u32, ctx: &ProbeContext, (dst, src): (usize, usize), count: usize, sides: u32) -> u32 {
    enter(api, arg(ctx, count), arg(ctx, dst), arg(ctx, src), sides, 0)
}

/// The side of a descriptor whose `CUmemorytype` is at `at`: HOST 1, DEVICE 2, ARRAY 3,
/// UNIFIED 4, the unified address in the `Device` field. Its address and memory.
fn side(at: u64) -> (u64, u32) {
    let ty = read_u64(at) as u32;
    match ty {
        1 => (read_u64(at + 8), ORMA_CUDA_HOST),
        2 => (read_u64(at + 16), ORMA_CUDA_DEVICE),
        3 => (0, ORMA_CUDA_DEVICE),
        _ => (read_u64(at + 16), ORMA_CUDA_UNIFIED),
    }
}

fn copy_nd(api: u32, desc: u64, bytes: u64, (src_at, dst_at): (u64, u64)) -> u32 {
    let (dst, d) = side(desc + dst_at);
    let (src, s) = side(desc + src_at);
    enter(api, bytes, dst, src, sides(d, s), 0)
}

fn area_2d(copy: u64) -> u64 {
    read_u64(copy + MEMCPY2D_WIDTH).wrapping_mul(read_u64(copy + MEMCPY2D_WIDTH + 8))
}

fn volume_3d(copy: u64) -> u64 {
    let [w, h, d] = [0, 8, 16].map(|o| read_u64(copy + MEMCPY3D_WIDTH + o));
    w.wrapping_mul(h).wrapping_mul(d)
}

#[uprobe]
pub fn cuda_launch(_ctx: ProbeContext) -> u32 {
    call(ORMA_CUDA_LAUNCH, 0)
}

#[uprobe]
pub fn cuda_graph_launch(_ctx: ProbeContext) -> u32 {
    call(ORMA_CUDA_GRAPH_LAUNCH, 0)
}

// (dst, src, ByteCount[, hStream]): cuMemcpy, the HtoD, DtoH and DtoD copies and their Async.
#[uprobe]
pub fn cuda_memcpy(ctx: ProbeContext) -> u32 {
    copy(ORMA_CUDA_MEMCPY, &ctx, (0, 1), 2, UU)
}

#[uprobe]
pub fn cuda_memcpy_htod(ctx: ProbeContext) -> u32 {
    copy(ORMA_CUDA_MEMCPY, &ctx, (0, 1), 2, DH)
}

#[uprobe]
pub fn cuda_memcpy_dtoh(ctx: ProbeContext) -> u32 {
    copy(ORMA_CUDA_MEMCPY, &ctx, (0, 1), 2, HD)
}

#[uprobe]
pub fn cuda_memcpy_dtod(ctx: ProbeContext) -> u32 {
    copy(ORMA_CUDA_MEMCPY, &ctx, (0, 1), 2, DD)
}

#[uprobe]
pub fn cuda_memcpy_async(ctx: ProbeContext) -> u32 {
    copy(ORMA_CUDA_MEMCPY_ASYNC, &ctx, (0, 1), 2, UU)
}

#[uprobe]
pub fn cuda_memcpy_htod_async(ctx: ProbeContext) -> u32 {
    copy(ORMA_CUDA_MEMCPY_ASYNC, &ctx, (0, 1), 2, DH)
}

#[uprobe]
pub fn cuda_memcpy_dtoh_async(ctx: ProbeContext) -> u32 {
    copy(ORMA_CUDA_MEMCPY_ASYNC, &ctx, (0, 1), 2, HD)
}

#[uprobe]
pub fn cuda_memcpy_dtod_async(ctx: ProbeContext) -> u32 {
    copy(ORMA_CUDA_MEMCPY_ASYNC, &ctx, (0, 1), 2, DD)
}

// (dstDevice, dstContext, srcDevice, srcContext, ByteCount[, hStream])
#[uprobe]
pub fn cuda_memcpy_peer(ctx: ProbeContext) -> u32 {
    copy(ORMA_CUDA_MEMCPY, &ctx, (0, 2), 4, DD)
}

#[uprobe]
pub fn cuda_memcpy_peer_async(ctx: ProbeContext) -> u32 {
    copy(ORMA_CUDA_MEMCPY_ASYNC, &ctx, (0, 2), 4, DD)
}

// (const CUDA_MEMCPY2D *pCopy[, hStream])
#[uprobe]
pub fn cuda_memcpy_2d(ctx: ProbeContext) -> u32 {
    let d = arg(&ctx, 0);
    copy_nd(
        ORMA_CUDA_MEMCPY,
        d,
        area_2d(d),
        (MEMCPY2D_SRC, MEMCPY2D_DST),
    )
}

#[uprobe]
pub fn cuda_memcpy_2d_async(ctx: ProbeContext) -> u32 {
    let d = arg(&ctx, 0);
    copy_nd(
        ORMA_CUDA_MEMCPY_ASYNC,
        d,
        area_2d(d),
        (MEMCPY2D_SRC, MEMCPY2D_DST),
    )
}

// (const CUDA_MEMCPY3D *pCopy[, hStream])
#[uprobe]
pub fn cuda_memcpy_3d(ctx: ProbeContext) -> u32 {
    let d = arg(&ctx, 0);
    copy_nd(
        ORMA_CUDA_MEMCPY,
        d,
        volume_3d(d),
        (MEMCPY3D_SRC, MEMCPY3D_DST),
    )
}

#[uprobe]
pub fn cuda_memcpy_3d_async(ctx: ProbeContext) -> u32 {
    let d = arg(&ctx, 0);
    copy_nd(
        ORMA_CUDA_MEMCPY_ASYNC,
        d,
        volume_3d(d),
        (MEMCPY3D_SRC, MEMCPY3D_DST),
    )
}

#[uprobe]
pub fn cuda_sync_stream(_ctx: ProbeContext) -> u32 {
    call(ORMA_CUDA_SYNC_STREAM, 0)
}

#[uprobe]
pub fn cuda_sync_ctx(_ctx: ProbeContext) -> u32 {
    call(ORMA_CUDA_SYNC_CTX, 0)
}

#[uprobe]
pub fn cuda_sync_event(_ctx: ProbeContext) -> u32 {
    call(ORMA_CUDA_SYNC_EVENT, 0)
}

// (pointer out, bytesize, ...): cuMemAlloc_v2, cuMemAllocAsync, cuMemAllocManaged
#[uprobe]
pub fn cuda_alloc(ctx: ProbeContext) -> u32 {
    enter(ORMA_CUDA_ALLOC, arg(&ctx, 1), 0, 0, 0, arg(&ctx, 0))
}

// The same: cuMemHostAlloc, cuMemAllocHost_v2
#[uprobe]
pub fn cuda_alloc_host(ctx: ProbeContext) -> u32 {
    enter(ORMA_CUDA_ALLOC_HOST, arg(&ctx, 1), 0, 0, 0, arg(&ctx, 0))
}

// (pointer[, ...]): the frees, cuMemHostUnregister
#[uprobe]
pub fn cuda_free(ctx: ProbeContext) -> u32 {
    enter(ORMA_CUDA_FREE, 0, arg(&ctx, 0), 0, 0, 0)
}

#[uprobe]
pub fn cuda_free_host(ctx: ProbeContext) -> u32 {
    enter(ORMA_CUDA_FREE_HOST, 0, arg(&ctx, 0), 0, 0, 0)
}

#[uprobe]
pub fn cuda_host_unregister(ctx: ProbeContext) -> u32 {
    enter(ORMA_CUDA_HOST_UNREGISTER, 0, arg(&ctx, 0), 0, 0, 0)
}

// (p, bytesize, Flags): cuMemHostRegister_v2
#[uprobe]
pub fn cuda_host_register(ctx: ProbeContext) -> u32 {
    enter(ORMA_CUDA_HOST_REGISTER, arg(&ctx, 1), arg(&ctx, 0), 0, 0, 0)
}

/// Every record says `UNSEEN`: the calls before the attach are not known.
#[uretprobe]
pub fn cuda_ret(ctx: RetProbeContext) -> u32 {
    let ns = now();
    if !mine(&ctx) || !streamed(tgid()) {
        return 0;
    }
    let Some(p) = take(&CUDA_CALLS) else {
        // The LRU map evicted it, or the call began before the attach or the stream.
        lost(LOST_UNPAIRED);
        return 0;
    };
    let result = ctx.ret::<i32>();
    let dst = if p.out == 0 {
        p.dst
    } else if result == 0 {
        read_u64(p.out)
    } else {
        0
    };
    let ev = orma_ev_cuda_call {
        duration_ns: ns.saturating_sub(p.ns),
        bytes: p.bytes,
        api: p.api,
        result,
        dst,
        src: p.src,
        sides: p.sides | ORMA_CUDA_UNSEEN,
        pad: 0,
    };
    emit(ORMA_EV_CUDA_CALL, ns, &ev, []);
    0
}
