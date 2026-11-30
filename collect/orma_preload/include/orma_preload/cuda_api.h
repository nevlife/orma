// The CUDA driver functions orma times (design 20.1), with cuda.h's prototypes but CUresult as int
// and handles opaque, so that orma builds without the CUDA toolkit. One X per exported variant:
// X(name, api, bytes, dst, src, sides, params, args). _ptds and _ptsz take the per-thread default
// stream; a parameter name has one type throughout, so that a test can call every entry.
#ifndef ORMA_PRELOAD_CUDA_API_H
#define ORMA_PRELOAD_CUDA_API_H

#include "orma_preload/orma_events.h"

#include <stddef.h>
#include <stdint.h>

typedef int CUresult;
typedef unsigned long long CUdeviceptr;
typedef struct CUctx_st * CUcontext;
typedef struct CUstream_st * CUstream;
typedef struct CUevent_st * CUevent;
typedef struct CUfunc_st * CUfunction;
typedef struct CUgraphExec_st * CUgraphExec;
typedef struct CUlaunchConfig_st CUlaunchConfig;

// CUDA_MEMCPY2D_v2 and CUDA_MEMCPY3D_v2.
typedef struct orma_cuda_memcpy2d
{
  size_t src_x, src_y;
  int src_type;
  const void * src_host;
  CUdeviceptr src_device;
  void * src_array;
  size_t src_pitch, dst_x, dst_y;
  int dst_type;
  void * dst_host;
  CUdeviceptr dst_device;
  void * dst_array;
  size_t dst_pitch, width, height;
} orma_cuda_memcpy2d;

typedef struct orma_cuda_memcpy3d
{
  size_t src_x, src_y, src_z, src_lod;
  int src_type;
  const void * src_host;
  CUdeviceptr src_device;
  void * src_array;
  void * reserved0;
  size_t src_pitch, src_height, dst_x, dst_y, dst_z, dst_lod;
  int dst_type;
  void * dst_host;
  CUdeviceptr dst_device;
  void * dst_array;
  void * reserved1;
  size_t dst_pitch, dst_height, width, height, depth;
} orma_cuda_memcpy3d;

_Static_assert(sizeof(void *) == 8, "CUDA's 64-bit layouts");
_Static_assert(offsetof(orma_cuda_memcpy2d, width) == 112, "CUDA_MEMCPY2D");
_Static_assert(offsetof(orma_cuda_memcpy3d, width) == 176, "CUDA_MEMCPY3D");

#define CUDA_ERROR_NOT_FOUND 500
// CU_GET_PROC_ADDRESS_PER_THREAD_DEFAULT_STREAM
#define ORMA_CU_PER_THREAD 2

#define ORMA_CU_COPY (CUdeviceptr ddst, CUdeviceptr dsrc, size_t count)
#define ORMA_CU_COPY_A (ddst, dsrc, count)
#define ORMA_CU_HTOD (CUdeviceptr ddst, const void * hsrc, size_t count)
#define ORMA_CU_HTOD_A (ddst, hsrc, count)
#define ORMA_CU_DTOH (void * hdst, CUdeviceptr dsrc, size_t count)
#define ORMA_CU_DTOH_A (hdst, dsrc, count)
#define ORMA_CU_PEER \
  (CUdeviceptr ddst, CUcontext dctx, CUdeviceptr dsrc, CUcontext sctx, size_t count)
#define ORMA_CU_PEER_A (ddst, dctx, dsrc, sctx, count)
#define ORMA_CU_2D (const orma_cuda_memcpy2d * copy2d)
#define ORMA_CU_3D (const orma_cuda_memcpy3d * copy3d)

#define ORMA_CU_COPY_S (CUdeviceptr ddst, CUdeviceptr dsrc, size_t count, CUstream stream)
#define ORMA_CU_COPY_SA (ddst, dsrc, count, stream)
#define ORMA_CU_HTOD_S (CUdeviceptr ddst, const void * hsrc, size_t count, CUstream stream)
#define ORMA_CU_HTOD_SA (ddst, hsrc, count, stream)
#define ORMA_CU_DTOH_S (void * hdst, CUdeviceptr dsrc, size_t count, CUstream stream)
#define ORMA_CU_DTOH_SA (hdst, dsrc, count, stream)
#define ORMA_CU_PEER_S                                                               \
  (CUdeviceptr ddst, CUcontext dctx, CUdeviceptr dsrc, CUcontext sctx, size_t count, \
   CUstream stream)
#define ORMA_CU_PEER_SA (ddst, dctx, dsrc, sctx, count, stream)
#define ORMA_CU_2D_S (const orma_cuda_memcpy2d * copy2d, CUstream stream)
#define ORMA_CU_3D_S (const orma_cuda_memcpy3d * copy3d, CUstream stream)

#define ORMA_CU_LAUNCH                                                                      \
  (CUfunction f, unsigned int gx, unsigned int gy, unsigned int gz, unsigned int bx,        \
   unsigned int by, unsigned int bz, unsigned int shared, CUstream stream, void ** kparams, \
   void ** extra)
#define ORMA_CU_LAUNCH_A (f, gx, gy, gz, bx, by, bz, shared, stream, kparams, extra)
#define ORMA_CU_LAUNCH_EX \
  (const CUlaunchConfig * config, CUfunction f, void ** kparams, void ** extra)
#define ORMA_CU_LAUNCH_EX_A (config, f, kparams, extra)
#define ORMA_CU_COOP                                                                 \
  (CUfunction f, unsigned int gx, unsigned int gy, unsigned int gz, unsigned int bx, \
   unsigned int by, unsigned int bz, unsigned int shared, CUstream stream, void ** kparams)
#define ORMA_CU_COOP_A (f, gx, gy, gz, bx, by, bz, shared, stream, kparams)

#define ORMA_CU_2D_BYTES ((uint64_t)copy2d->width * copy2d->height)
#define ORMA_CU_3D_BYTES ((uint64_t)copy3d->width * copy3d->height * copy3d->depth)

// The record's dst, src and sides (design 20.1.1), evaluated once the call returned as r.
#define ORMA_CU_ADDR(p) ((uint64_t)(uintptr_t)(p))
#define ORMA_CU_OUT(p) (r == 0 && (p) != NULL ? (uint64_t) * (p) : 0)
#define ORMA_CU_HOST_OUT(p) (r == 0 && (p) != NULL ? ORMA_CU_ADDR(*(p)) : 0)
#define ORMA_CU_SIDES(dst, src) ((uint32_t)(dst) | (uint32_t)(src) << 4)
#define ORMA_CU_UU ORMA_CU_SIDES(ORMA_CUDA_UNIFIED, ORMA_CUDA_UNIFIED)
#define ORMA_CU_DD ORMA_CU_SIDES(ORMA_CUDA_DEVICE, ORMA_CUDA_DEVICE)
#define ORMA_CU_DH ORMA_CU_SIDES(ORMA_CUDA_DEVICE, ORMA_CUDA_HOST)
#define ORMA_CU_HD ORMA_CU_SIDES(ORMA_CUDA_HOST, ORMA_CUDA_DEVICE)

// CUmemorytype of a 2D or 3D descriptor: HOST 1, DEVICE 2, ARRAY 3, UNIFIED 4. A unified side's
// address is its Device field.
static inline uint32_t orma_cu_side(int type)
{
  return type == 1 ? ORMA_CUDA_HOST : type == 2 || type == 3 ? ORMA_CUDA_DEVICE : ORMA_CUDA_UNIFIED;
}

static inline uint64_t orma_cu_at(int type, const void * host, CUdeviceptr device)
{
  return type == 1 ? ORMA_CU_ADDR(host) : type == 3 ? 0 : device;
}

#define ORMA_CU_2D_DST orma_cu_at(copy2d->dst_type, copy2d->dst_host, copy2d->dst_device)
#define ORMA_CU_2D_SRC orma_cu_at(copy2d->src_type, copy2d->src_host, copy2d->src_device)
#define ORMA_CU_2D_SIDES \
  ORMA_CU_SIDES(orma_cu_side(copy2d->dst_type), orma_cu_side(copy2d->src_type))
#define ORMA_CU_3D_DST orma_cu_at(copy3d->dst_type, copy3d->dst_host, copy3d->dst_device)
#define ORMA_CU_3D_SRC orma_cu_at(copy3d->src_type, copy3d->src_host, copy3d->src_device)
#define ORMA_CU_3D_SIDES \
  ORMA_CU_SIDES(orma_cu_side(copy3d->dst_type), orma_cu_side(copy3d->src_type))

#define ORMA_CUDA_FUNCTIONS(X)                                                                     \
  X(cuLaunchKernel, LAUNCH, 0, 0, 0, 0, ORMA_CU_LAUNCH, ORMA_CU_LAUNCH_A)                          \
  X(cuLaunchKernel_ptsz, LAUNCH, 0, 0, 0, 0, ORMA_CU_LAUNCH, ORMA_CU_LAUNCH_A)                     \
  X(cuLaunchKernelEx, LAUNCH, 0, 0, 0, 0, ORMA_CU_LAUNCH_EX, ORMA_CU_LAUNCH_EX_A)                  \
  X(cuLaunchKernelEx_ptsz, LAUNCH, 0, 0, 0, 0, ORMA_CU_LAUNCH_EX, ORMA_CU_LAUNCH_EX_A)             \
  X(cuLaunchCooperativeKernel, LAUNCH, 0, 0, 0, 0, ORMA_CU_COOP, ORMA_CU_COOP_A)                   \
  X(cuLaunchCooperativeKernel_ptsz, LAUNCH, 0, 0, 0, 0, ORMA_CU_COOP, ORMA_CU_COOP_A)              \
  X(cuGraphLaunch, GRAPH_LAUNCH, 0, 0, 0, 0, (CUgraphExec graph, CUstream stream),                 \
    (graph, stream))                                                                               \
  X(cuGraphLaunch_ptsz, GRAPH_LAUNCH, 0, 0, 0, 0, (CUgraphExec graph, CUstream stream),            \
    (graph, stream))                                                                               \
  X(cuMemcpy, MEMCPY, count, ddst, dsrc, ORMA_CU_UU, ORMA_CU_COPY, ORMA_CU_COPY_A)                 \
  X(cuMemcpy_ptds, MEMCPY, count, ddst, dsrc, ORMA_CU_UU, ORMA_CU_COPY, ORMA_CU_COPY_A)            \
  X(cuMemcpyHtoD_v2, MEMCPY, count, ddst, ORMA_CU_ADDR(hsrc), ORMA_CU_DH, ORMA_CU_HTOD,            \
    ORMA_CU_HTOD_A)                                                                                \
  X(cuMemcpyHtoD_v2_ptds, MEMCPY, count, ddst, ORMA_CU_ADDR(hsrc), ORMA_CU_DH, ORMA_CU_HTOD,       \
    ORMA_CU_HTOD_A)                                                                                \
  X(cuMemcpyDtoH_v2, MEMCPY, count, ORMA_CU_ADDR(hdst), dsrc, ORMA_CU_HD, ORMA_CU_DTOH,            \
    ORMA_CU_DTOH_A)                                                                                \
  X(cuMemcpyDtoH_v2_ptds, MEMCPY, count, ORMA_CU_ADDR(hdst), dsrc, ORMA_CU_HD, ORMA_CU_DTOH,       \
    ORMA_CU_DTOH_A)                                                                                \
  X(cuMemcpyDtoD_v2, MEMCPY, count, ddst, dsrc, ORMA_CU_DD, ORMA_CU_COPY, ORMA_CU_COPY_A)          \
  X(cuMemcpyDtoD_v2_ptds, MEMCPY, count, ddst, dsrc, ORMA_CU_DD, ORMA_CU_COPY, ORMA_CU_COPY_A)     \
  X(cuMemcpy2D_v2, MEMCPY, ORMA_CU_2D_BYTES, ORMA_CU_2D_DST, ORMA_CU_2D_SRC, ORMA_CU_2D_SIDES,     \
    ORMA_CU_2D, (copy2d))                                                                          \
  X(cuMemcpy2D_v2_ptds, MEMCPY, ORMA_CU_2D_BYTES, ORMA_CU_2D_DST, ORMA_CU_2D_SRC,                  \
    ORMA_CU_2D_SIDES, ORMA_CU_2D, (copy2d))                                                        \
  X(cuMemcpy2DUnaligned_v2, MEMCPY, ORMA_CU_2D_BYTES, ORMA_CU_2D_DST, ORMA_CU_2D_SRC,              \
    ORMA_CU_2D_SIDES, ORMA_CU_2D, (copy2d))                                                        \
  X(cuMemcpy2DUnaligned_v2_ptds, MEMCPY, ORMA_CU_2D_BYTES, ORMA_CU_2D_DST, ORMA_CU_2D_SRC,         \
    ORMA_CU_2D_SIDES, ORMA_CU_2D, (copy2d))                                                        \
  X(cuMemcpy3D_v2, MEMCPY, ORMA_CU_3D_BYTES, ORMA_CU_3D_DST, ORMA_CU_3D_SRC, ORMA_CU_3D_SIDES,     \
    ORMA_CU_3D, (copy3d))                                                                          \
  X(cuMemcpy3D_v2_ptds, MEMCPY, ORMA_CU_3D_BYTES, ORMA_CU_3D_DST, ORMA_CU_3D_SRC,                  \
    ORMA_CU_3D_SIDES, ORMA_CU_3D, (copy3d))                                                        \
  X(cuMemcpyPeer, MEMCPY, count, ddst, dsrc, ORMA_CU_DD, ORMA_CU_PEER, ORMA_CU_PEER_A)             \
  X(cuMemcpyPeer_ptds, MEMCPY, count, ddst, dsrc, ORMA_CU_DD, ORMA_CU_PEER, ORMA_CU_PEER_A)        \
  X(cuMemcpyAsync, MEMCPY_ASYNC, count, ddst, dsrc, ORMA_CU_UU, ORMA_CU_COPY_S, ORMA_CU_COPY_SA)   \
  X(cuMemcpyAsync_ptsz, MEMCPY_ASYNC, count, ddst, dsrc, ORMA_CU_UU, ORMA_CU_COPY_S,               \
    ORMA_CU_COPY_SA)                                                                               \
  X(cuMemcpyHtoDAsync_v2, MEMCPY_ASYNC, count, ddst, ORMA_CU_ADDR(hsrc), ORMA_CU_DH,               \
    ORMA_CU_HTOD_S, ORMA_CU_HTOD_SA)                                                               \
  X(cuMemcpyHtoDAsync_v2_ptsz, MEMCPY_ASYNC, count, ddst, ORMA_CU_ADDR(hsrc), ORMA_CU_DH,          \
    ORMA_CU_HTOD_S, ORMA_CU_HTOD_SA)                                                               \
  X(cuMemcpyDtoHAsync_v2, MEMCPY_ASYNC, count, ORMA_CU_ADDR(hdst), dsrc, ORMA_CU_HD,               \
    ORMA_CU_DTOH_S, ORMA_CU_DTOH_SA)                                                               \
  X(cuMemcpyDtoHAsync_v2_ptsz, MEMCPY_ASYNC, count, ORMA_CU_ADDR(hdst), dsrc, ORMA_CU_HD,          \
    ORMA_CU_DTOH_S, ORMA_CU_DTOH_SA)                                                               \
  X(cuMemcpyDtoDAsync_v2, MEMCPY_ASYNC, count, ddst, dsrc, ORMA_CU_DD, ORMA_CU_COPY_S,             \
    ORMA_CU_COPY_SA)                                                                               \
  X(cuMemcpyDtoDAsync_v2_ptsz, MEMCPY_ASYNC, count, ddst, dsrc, ORMA_CU_DD, ORMA_CU_COPY_S,        \
    ORMA_CU_COPY_SA)                                                                               \
  X(cuMemcpy2DAsync_v2, MEMCPY_ASYNC, ORMA_CU_2D_BYTES, ORMA_CU_2D_DST, ORMA_CU_2D_SRC,            \
    ORMA_CU_2D_SIDES, ORMA_CU_2D_S, (copy2d, stream))                                              \
  X(cuMemcpy2DAsync_v2_ptsz, MEMCPY_ASYNC, ORMA_CU_2D_BYTES, ORMA_CU_2D_DST, ORMA_CU_2D_SRC,       \
    ORMA_CU_2D_SIDES, ORMA_CU_2D_S, (copy2d, stream))                                              \
  X(cuMemcpy3DAsync_v2, MEMCPY_ASYNC, ORMA_CU_3D_BYTES, ORMA_CU_3D_DST, ORMA_CU_3D_SRC,            \
    ORMA_CU_3D_SIDES, ORMA_CU_3D_S, (copy3d, stream))                                              \
  X(cuMemcpy3DAsync_v2_ptsz, MEMCPY_ASYNC, ORMA_CU_3D_BYTES, ORMA_CU_3D_DST, ORMA_CU_3D_SRC,       \
    ORMA_CU_3D_SIDES, ORMA_CU_3D_S, (copy3d, stream))                                              \
  X(cuMemcpyPeerAsync, MEMCPY_ASYNC, count, ddst, dsrc, ORMA_CU_DD, ORMA_CU_PEER_S,                \
    ORMA_CU_PEER_SA)                                                                               \
  X(cuMemcpyPeerAsync_ptsz, MEMCPY_ASYNC, count, ddst, dsrc, ORMA_CU_DD, ORMA_CU_PEER_S,           \
    ORMA_CU_PEER_SA)                                                                               \
  X(cuStreamSynchronize, SYNC_STREAM, 0, 0, 0, 0, (CUstream stream), (stream))                     \
  X(cuStreamSynchronize_ptsz, SYNC_STREAM, 0, 0, 0, 0, (CUstream stream), (stream))                \
  X(cuCtxSynchronize, SYNC_CTX, 0, 0, 0, 0, (void), ())                                            \
  X(cuCtxSynchronize_v2, SYNC_CTX, 0, 0, 0, 0, (CUcontext ctx), (ctx))                             \
  X(cuEventSynchronize, SYNC_EVENT, 0, 0, 0, 0, (CUevent event), (event))                          \
  X(cuMemAlloc_v2, ALLOC, count, ORMA_CU_OUT(dptr_out), 0, 0,                                      \
    (CUdeviceptr * dptr_out, size_t count), (dptr_out, count))                                     \
  X(cuMemAllocAsync, ALLOC, count, ORMA_CU_OUT(dptr_out), 0, 0,                                    \
    (CUdeviceptr * dptr_out, size_t count, CUstream stream), (dptr_out, count, stream))            \
  X(cuMemAllocAsync_ptsz, ALLOC, count, ORMA_CU_OUT(dptr_out), 0, 0,                               \
    (CUdeviceptr * dptr_out, size_t count, CUstream stream), (dptr_out, count, stream))            \
  X(cuMemAllocManaged, ALLOC, count, ORMA_CU_OUT(dptr_out), 0, 0,                                  \
    (CUdeviceptr * dptr_out, size_t count, unsigned int flags), (dptr_out, count, flags))          \
  X(cuMemHostAlloc, ALLOC_HOST, count, ORMA_CU_HOST_OUT(hptr_out), 0, 0,                           \
    (void ** hptr_out, size_t count, unsigned int flags), (hptr_out, count, flags))                \
  X(cuMemAllocHost_v2, ALLOC_HOST, count, ORMA_CU_HOST_OUT(hptr_out), 0, 0,                        \
    (void ** hptr_out, size_t count), (hptr_out, count))                                           \
  X(cuMemFree_v2, FREE, 0, dptr, 0, 0, (CUdeviceptr dptr), (dptr))                                 \
  X(cuMemFreeAsync, FREE, 0, dptr, 0, 0, (CUdeviceptr dptr, CUstream stream), (dptr, stream))      \
  X(cuMemFreeAsync_ptsz, FREE, 0, dptr, 0, 0, (CUdeviceptr dptr, CUstream stream), (dptr, stream)) \
  X(cuMemFreeHost, FREE_HOST, 0, ORMA_CU_ADDR(hptr), 0, 0, (void * hptr), (hptr))                  \
  X(cuMemHostRegister_v2, HOST_REGISTER, count, ORMA_CU_ADDR(hptr), 0, 0,                          \
    (void * hptr, size_t count, unsigned int flags), (hptr, count, flags))                         \
  X(cuMemHostUnregister, HOST_UNREGISTER, 0, ORMA_CU_ADDR(hptr), 0, 0, (void * hptr), (hptr))

// cuGetProcAddress before CUDA 12 had no status argument; _v2 points it at a
// CUdriverProcAddressQueryResult.
typedef CUresult (*orma_cu_get_proc_address)(const char *, void **, int, uint64_t);
typedef CUresult (*orma_cu_get_proc_address_v2)(const char *, void **, int, uint64_t, int *);

#endif  // ORMA_PRELOAD_CUDA_API_H
