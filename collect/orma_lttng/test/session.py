"""What the LTTng tests share: a private session daemon (its own LTTNG_HOME, so a test neither
uses nor starts the user's daemon), babeltrace's events, the flux caller, and the agreement
workload with its counts. Homes sit under /tmp because the daemon's unix socket paths must fit in
108 bytes."""

import itertools
import os
import re
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import time
from collections import Counter
from contextlib import contextmanager
from pathlib import Path

from ament_index_python.packages import get_package_prefix, get_package_share_directory

HERE = Path(__file__).resolve().parent
COUNT = 400


def cpus(n):
    """`n` CPUs this process may run on: 8 onwards where allowed (the timing CPUs on the hosts
    these tests were written for), otherwise the last `n` of the allowed set (a container's)."""
    allowed = sorted(os.sched_getaffinity(0))
    wanted = [c for c in range(8, 8 + n) if c in allowed]
    picked = wanted if len(wanted) == n else allowed[-n:]
    return (picked * n)[:n]  # fewer CPUs than n: some share one


@contextmanager
def daemon():
    home = tempfile.mkdtemp(prefix="orma-lt-", dir="/tmp")
    env = dict(os.environ, LTTNG_HOME=home)
    subprocess.run(["lttng-sessiond", "--no-kernel", "--daemonize"], env=env, check=True)
    try:
        yield env
    finally:
        pid = open(os.path.join(home, ".lttng", "lttng-sessiond.pid")).read().strip()
        subprocess.run(["kill", pid], check=False)
        for _ in range(50):
            if not os.path.exists(f"/proc/{pid}"):
                break
            time.sleep(0.1)
        shutil.rmtree(home, ignore_errors=True)


def lttng(env, *args):
    subprocess.run(
        ["lttng", "--no-sessiond", *args], env=env, check=True, stdout=subprocess.DEVNULL
    )


@contextmanager
def session(env, out, events):
    """A started session writing to `out`, with `events` and the vpid and vtid contexts."""
    name = f"orma_test_{os.getpid()}"
    lttng(env, "create", name, "--output", str(out))
    try:
        lttng(env, "enable-event", "--userspace", events, "--session", name)
        lttng(env, "add-context", "--userspace", "-t", "vpid", "-t", "vtid", "--session", name)
        lttng(env, "start", name)
        yield
        lttng(env, "stop", name)
    finally:
        lttng(env, "destroy", name)


def events(trace):
    """(name, fields) of each event; fields are text, arrays as lists of text."""
    run = subprocess.run(
        ["babeltrace", "--no-delta", "-n", "payload,context", str(trace)],
        capture_output=True,
        text=True,
    )
    if "[error]" in run.stderr:
        raise RuntimeError(f"babeltrace: {run.stderr}")
    for line in run.stdout.splitlines():
        m = re.search(r" (\w+:\w+): (.*)$", line)
        if not m:
            continue
        fields = {}
        for key, array, value in re.findall(
            r'(\w+) = (?:\[ ((?:\[\d+\] = \w+(?:, )?)*) ?\]|("[^"]*"|-?\w+))', m[2]
        ):
            fields[key] = re.findall(r"\] = (\w+)", array) if array else value
        yield m[1], fields


def count(evs):
    return Counter(name for name, _ in evs)


CALLER = Path(__file__).resolve().parents[3] / "daemon/orma_daemon/test/flux_caller.c"


def flux_caller(out):
    """Builds orma_daemon's flux caller against the workspace's flux_ffi into `out`."""
    for p in os.environ.get("CMAKE_PREFIX_PATH", "").split(":"):
        if p and (Path(p) / "include/flux.h").is_file():
            prefix = Path(p)
            break
    else:
        raise RuntimeError("flux_ffi is not under CMAKE_PREFIX_PATH: source the workspace")
    exe = Path(out) / "flux_caller"
    subprocess.run(
        ["cc", "-O2", "-I", prefix / "include", CALLER, "-L", prefix / "lib", "-lflux_ffi"]
        + ["-Wl,-rpath," + str(prefix / "lib"), "-o", exe],
        check=True,
    )
    return exe


def wait_for(check, what, seconds=10):
    deadline = time.monotonic() + seconds
    while not check():
        if time.monotonic() > deadline:
            sys.exit(f"timed out waiting for {what}")
        time.sleep(0.05)


@contextmanager
def workload(node, env, lttng_home, started, flux_caller=None):
    """Both libraries in each process (LD_PRELOAD=liborma_preload.so:liborma_lttng.so): a C++
    publisher and subscriber, an rclpy pair with orma_rclpy and, if given, the flux caller, on
    four CPUs (`cpus`). Calls `started` with their pids once they run, so that a recording can target
    them; yields the pids and a window that starts 2.5 s later, when orma-collectd has armed their
    shared memory files, and ends after the publishing; ends them on exit."""
    libs = [
        Path(get_package_prefix(p)) / "lib" / f"lib{p}.so" for p in ("orma_preload", "orma_lttng")
    ]
    autoload = Path(get_package_share_directory("orma_rclpy")) / "autoload"
    wenv = dict(
        env,
        LD_PRELOAD=":".join(map(str, libs)),
        LTTNG_HOME=str(lttng_home),
        PYTHONPATH=f"{autoload}:{env.get('PYTHONPATH', '')}",
    )
    c = cpus(4)
    cmds = [
        ([node, "sub"], c[0]),
        ([node, "pub", str(COUNT)], c[1]),
        ([sys.executable, HERE / "node.py", "sub"], c[2]),
        ([sys.executable, HERE / "node.py", "pub", str(COUNT)], c[3]),
    ]
    procs = [
        subprocess.Popen(
            ["taskset", "-c", str(cpu), *cmd],
            env=wenv,
            start_new_session=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        for cmd, cpu in cmds
    ]
    flux = None
    if flux_caller:
        flux = subprocess.Popen(
            ["taskset", "-c", str(c[3]), flux_caller],
            env=wenv,
            stdin=subprocess.PIPE,
            stdout=subprocess.DEVNULL,
            text=True,
        )
    pids = {p.pid for p in procs} | ({flux.pid} if flux else set())
    t0 = time.monotonic_ns() + 2_500_000_000
    started(pids)
    time.sleep(max(0, t0 - time.monotonic_ns()) / 1e9)
    if flux:
        flux.stdin.write("go\n")
        flux.stdin.flush()
    time.sleep(4.5)
    t1 = time.monotonic_ns()
    time.sleep(0.5)
    try:
        yield pids, (t0, t1)
    finally:
        for p in procs:
            os.killpg(p.pid, signal.SIGINT)
        for p in procs + ([flux] if flux else []):
            p.wait(timeout=20)


def names():
    """orma event number to the LTTng event that carries it."""
    header = Path(get_package_prefix("orma_preload")) / "include/orma_preload/orma_preload"
    out = {}
    text = (header / "orma_events.h").read_text()
    for name, n in re.findall(r"#define ORMA_EV_(\w+) (\d+)", text):
        name = name.lower()
        flux = name.removeprefix("flux_")
        out[int(n)] = f"flux:{flux}" if flux != name else f"orma:{name}"
    return out


def preload_events(rec, pids):
    """(time, LTTng name) of each event of `pids` in a recording's event files."""
    by_id, out = names(), []
    for f in sorted((rec / "events").glob("*.ormaev")):
        data = f.read_bytes()
        at = 16
        while at < len(data):
            pid, _, event, length, _, t = struct.unpack_from("<IIHHIQ", data, at)
            if pid in pids:
                out.append((t, by_id[event]))
            at += 8 + length
    return out


def lttng_events(ctf, pids):
    """(time, name) of each orma and flux event of `pids` in CTF."""
    run = subprocess.run(
        ["babeltrace", "--clock-cycles", "--no-delta", "-n", "payload,context", str(ctf)],
        capture_output=True,
        text=True,
        check=True,
    )
    out = []
    for line in run.stdout.splitlines():
        m = re.match(r"\[(\d+)\] \S+ ((?:orma|flux):\w+): .*vpid = (\d+)", line)
        if m and int(m[3]) in pids and m[2] != "orma:missing":
            out.append((int(m[1]), m[2]))
    return out


def quiet(window, *methods, span=10_000_000):
    """`window` with each edge moved to the middle of the widest gap between the events of all
    `methods` within `span` ns of it. The methods stamp one call microseconds apart, so an edge at
    an arbitrary instant can take it into one method's count and not another's."""

    def edge(t):
        near = sorted(e[0] for events in methods for e in events if abs(e[0] - t) < span)
        a, b = max(itertools.pairwise([t - span, *near, t + span]), key=lambda g: g[1] - g[0])
        return (a + b) // 2

    return edge(window[0]), edge(window[1])


def in_window(events, window):
    """Events per name in `window`."""
    return Counter(name for t, name in events if window[0] <= t < window[1])


def print_counts(a, b):
    print(f"{'event':48} {'preload':>8} {'lttng':>8}")
    for event in sorted(set(a) | set(b)):
        print(f"{event:48} {a[event]:8} {b[event]:8}")
