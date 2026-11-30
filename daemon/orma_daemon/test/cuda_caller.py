"""Calls every CUDA driver function ormad attaches to in a stand-in libcuda.so.1 (fake_cuda.c), a
known number of times with known sizes, for accuracy.py's gpu case. A second thread calls
cuCtxSynchronize meanwhile. Prints "pid worker_tid", waits for "go", calls, prints the records
it expects as JSON [[api, bytes, result, sides, count], ...], and waits for a line before it
exits.

    cuda_caller.py LIBCUDA TIMES
"""

import collections
import ctypes
import json
import os
import sys
import threading
import time

lib = ctypes.CDLL(sys.argv[1])
times = int(sys.argv[2])
V, U64, SZ, U = ctypes.c_void_p, ctypes.c_uint64, ctypes.c_size_t, ctypes.c_uint
LAUNCH, GRAPH, MEMCPY, MEMCPY_ASYNC, SYNC_STREAM, SYNC_CTX, SYNC_EVENT, ALLOC, FREE = range(9)
ALLOC_HOST, FREE_HOST, HOST_REGISTER, HOST_UNREGISTER = range(9, 13)
# dst | src << 4 of UNIFIED 0, HOST 1, DEVICE 2 (design 20.1.1); the zeroed 2D and 3D descriptors
# say neither.
UU, DD, DH, HD = 0x00, 0x22, 0x12, 0x21
RESULT = {"cuEventSynchronize": 600, "cuMemFreeHost": 1}
expect = collections.Counter()


def memcpy(base, peer=False, stream=False):
    def call(f, k):
        n = base + k
        args = [U64(1), V(2), U64(3), V(4), SZ(n)] if peer else [U64(1), U64(2), SZ(n)]
        f(*args, *([V(5)] if stream else []))
        return n

    return call


def copy_2d(f, k):
    desc = (U64 * 16)()
    desc[14], desc[15] = 64, 8 + k
    f(ctypes.byref(desc), V(5))
    return 64 * (8 + k)


def copy_3d(f, k):
    desc = (U64 * 25)()
    desc[22], desc[23], desc[24] = 16, 4, 2 + k
    f(ctypes.byref(desc), V(5))
    return 16 * 4 * (2 + k)


def alloc(f, k):
    out = U64()
    n = (1 << 20) + k
    f(ctypes.byref(out), SZ(n), V(0))
    return n


def register(f, k):
    n = 4096 + k
    f(V(0x1000), SZ(n), U(0))
    return n


def plain(f, k):
    f(V(0), U(1), U(1), U(1), U(1), U(1), U(1), U(0), V(0), V(0), V(0))
    return 0


GROUPS = [
    (
        LAUNCH,
        plain,
        UU,
        "cuLaunchKernel cuLaunchKernel_ptsz cuLaunchKernelEx cuLaunchKernelEx_ptsz",
    ),
    (LAUNCH, plain, UU, "cuLaunchCooperativeKernel cuLaunchCooperativeKernel_ptsz"),
    (GRAPH, plain, UU, "cuGraphLaunch cuGraphLaunch_ptsz"),
    (MEMCPY, memcpy(4096), UU, "cuMemcpy cuMemcpy_ptds"),
    (MEMCPY, memcpy(4096), DH, "cuMemcpyHtoD_v2 cuMemcpyHtoD_v2_ptds"),
    (MEMCPY, memcpy(4096), HD, "cuMemcpyDtoH_v2 cuMemcpyDtoH_v2_ptds"),
    (MEMCPY, memcpy(4096), DD, "cuMemcpyDtoD_v2 cuMemcpyDtoD_v2_ptds"),
    (MEMCPY_ASYNC, memcpy(8192, stream=True), UU, "cuMemcpyAsync cuMemcpyAsync_ptsz"),
    (MEMCPY_ASYNC, memcpy(8192, stream=True), DH, "cuMemcpyHtoDAsync_v2 cuMemcpyHtoDAsync_v2_ptsz"),
    (MEMCPY_ASYNC, memcpy(8192, stream=True), HD, "cuMemcpyDtoHAsync_v2 cuMemcpyDtoHAsync_v2_ptsz"),
    (MEMCPY_ASYNC, memcpy(8192, stream=True), DD, "cuMemcpyDtoDAsync_v2 cuMemcpyDtoDAsync_v2_ptsz"),
    (MEMCPY, memcpy(12288, peer=True), DD, "cuMemcpyPeer cuMemcpyPeer_ptds"),
    (MEMCPY_ASYNC, memcpy(16384, True, True), DD, "cuMemcpyPeerAsync cuMemcpyPeerAsync_ptsz"),
    (MEMCPY, copy_2d, UU, "cuMemcpy2D_v2 cuMemcpy2D_v2_ptds"),
    (MEMCPY_ASYNC, copy_2d, UU, "cuMemcpy2DAsync_v2 cuMemcpy2DAsync_v2_ptsz"),
    (MEMCPY, copy_3d, UU, "cuMemcpy3D_v2 cuMemcpy3D_v2_ptds"),
    (MEMCPY_ASYNC, copy_3d, UU, "cuMemcpy3DAsync_v2 cuMemcpy3DAsync_v2_ptsz"),
    (SYNC_STREAM, plain, UU, "cuStreamSynchronize cuStreamSynchronize_ptsz"),
    (SYNC_CTX, plain, UU, "cuCtxSynchronize_v2"),
    (SYNC_EVENT, plain, UU, "cuEventSynchronize"),
    (ALLOC, alloc, UU, "cuMemAlloc_v2 cuMemAllocAsync cuMemAllocAsync_ptsz cuMemAllocManaged"),
    (ALLOC_HOST, alloc, UU, "cuMemHostAlloc cuMemAllocHost_v2"),
    (FREE, plain, UU, "cuMemFree_v2 cuMemFreeAsync cuMemFreeAsync_ptsz"),
    (FREE_HOST, plain, UU, "cuMemFreeHost"),
    (HOST_REGISTER, register, UU, "cuMemHostRegister_v2"),
    (HOST_UNREGISTER, plain, UU, "cuMemHostUnregister"),
]


def worker(go, tids):
    tids.append(threading.get_native_id())
    go.wait()
    for _ in range(times):
        lib.cuCtxSynchronize()


go, tids = threading.Event(), []
other = threading.Thread(target=worker, args=(go, tids))
other.start()
while not tids:
    time.sleep(0.01)
print(os.getpid(), tids[0], flush=True)
sys.stdin.readline()
go.set()
for api, call, sides, names in GROUPS:
    for k, name in enumerate(names.split()):
        f = getattr(lib, name)
        for _ in range(times):
            expect[(api, call(f, k), RESULT.get(name, 0), sides)] += 1
other.join()
expect[(SYNC_CTX, 0, 0, UU)] += times
print(json.dumps([[*k, n] for k, n in expect.items()]), flush=True)
sys.stdin.readline()
