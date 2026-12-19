#!/usr/bin/env python3
"""Ground truth: nodes that know what they did, recorded by orma, compared with the recording and
with the report built from it (design 20.17.9). No root: preload only.

    truth.py run OUT.json [--rmw R]... [--options plain|all]... [--domain N] [--keep DIR]
    truth.py compare A.json B.json [--allowed FILE]

`run` records each rmw with each option set for 9 s and writes every compared value with its truth
to OUT.json; it exits 1 when a value is outside its tolerance. The nodes of a case, all at once:

- rclpy uint8[] (1000 B) publisher at 10 Hz spending 30 ms of CPU each, and a subscriber whose
  callback spends 10 ms of CPU and sleeps 10 ms;
- rclpy String publisher at 20 Hz and a subscriber that exits partway into the recording;
- rclpy String publisher that exits and starts again under the same node name;
- rclpy uint8[] publisher at 200 Hz and a depth 1 subscriber that sleeps 20 ms: forced losses;
- rclcpp uint8[] publisher and sink of orma_integration at 50 Hz (the sink keeps each sequence
  number and publish time), and demo_nodes_cpp talker and listener (String, 1 Hz, by their log).

`compare` takes the outputs of two distributions and fails when a value is in tolerance on one and
not on the other, is null on one only, or an event ratio differs by more than 5 %; the differences
in FILE (with their reasons) are allowed, and an entry that matches no difference fails as stale.
"""

import argparse
import fnmatch
import glob
import json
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
from pathlib import Path

from ament_index_python.packages import get_package_prefix
from orma_cli import consistency, report

HERE = Path(__file__).resolve().parent
RMWS = ("rmw_fastrtps_cpp", "rmw_cyclonedds_cpp", "rmw_zenoh_cpp")
OPTIONS = {"plain": [], "all": ["--loss", "--rmw", "--dds", "--bandwidth"]}
SETTLE_S, RECORD_S, LIFE_S = 3.0, 9, 16.0
# Tolerances (design 20.17.9).
COUNT = (2, 0.01)  # messages: one each side of the recording's edges, and 1 %
DURATION = (0.5e6, 0.10)  # callback mean: 0.5 ms and 10 %
CPU = (2.0, 0.05)  # process CPU: 2 points and 5 %
SEQUENCE_LOSS = (3, 0.03)
PAIRING_S = 5.0  # a pairing loss is counted this late; the last 5 s are not judged
EVENT_SHARE = 0.05
EVENT_TYPES = ("RCLCPP_PUBLISH", "RCL_PUBLISH", "RMW_PUBLISH_RET", "RMW_TAKE", "CALLBACK_START")


def within(rec, truth, tol):
    absolute, share = tol
    return abs(rec - truth) <= absolute + share * abs(truth)


class Case:
    def __init__(self, rmw, options, domain, root):
        self.rmw, self.options = rmw, options
        self.dir = root / f"{rmw}.{options}"
        shutil.rmtree(self.dir, ignore_errors=True)
        self.dir.mkdir(parents=True)
        self.env = dict(os.environ, RMW_IMPLEMENTATION=rmw, ROS_DOMAIN_ID=str(domain),
                        ROS_AUTOMATIC_DISCOVERY_RANGE="LOCALHOST",
                        RCUTILS_CONSOLE_OUTPUT_FORMAT="{time} {message}")  # fmt: skip
        self.procs = []

    def start(self, argv, log=None, preload=True):
        out = open(self.dir / (log or "null.log"), "a")
        prefix = ["orma", "run", "--method", "preload", "--"] if preload else []
        p = subprocess.Popen(prefix + argv, env=self.env, cwd=self.dir, stdout=out,
                             stderr=subprocess.STDOUT, start_new_session=True)  # fmt: skip
        self.procs.append(p)
        return p

    def node(self, role, topic, kind, out, **kw):
        argv = [sys.executable, str(HERE / "truth_node.py"), role, topic, kind, out]
        for k, v in kw.items():
            argv += [f"--{k}", str(v)]
        return self.start(argv)

    def run(self):
        # orma-collectd up and scanning before the nodes make their files.
        subprocess.run(["orma", "status"], env=self.env, capture_output=True, check=False)
        router = None
        if self.rmw == "rmw_zenoh_cpp":
            router = self.start(["ros2", "run", "rmw_zenoh_cpp", "rmw_zenohd"], preload=False)
            time.sleep(1)
        life = LIFE_S
        self.node("pub", "/truth_u8", "u8", "u8_pub.json", hz=10, burn=30, secs=life, name="u8_pub")
        self.node(
            "sub", "/truth_u8", "u8", "u8_sub.json", burn=10, sleep=10, secs=life, name="u8_sub"
        )
        self.node("pub", "/truth_str", "str", "str_pub.json", hz=20, secs=life, name="str_pub")
        self.node(
            "sub", "/truth_str", "str", "str_sub.json", secs=SETTLE_S + RECORD_S / 2, name="str_sub"
        )
        self.node(
            "pub", "/truth_restart", "str", "re_pub1.json", hz=10, secs=SETTLE_S + 3, name="re_pub"
        )
        self.node("sub", "/truth_restart", "str", "re_sub.json", secs=life, name="re_sub")
        self.node(
            "pub", "/truth_burst", "u8", "burst_pub.json", hz=200, secs=life, name="burst_pub"
        )
        self.node(
            "sub",
            "/truth_burst",
            "u8",
            "burst_sub.json",
            sleep=20,
            depth=1,
            secs=life,
            name="burst_sub",
        )
        tc = get_package_prefix("orma_integration") + "/lib/orma_integration/"
        stop = ["timeout", "-s", "INT", str(life)]
        self.start(stop + [tc + "tc_pub", "--ros-args", "-p", "topics:=1", "-p", "rate_hz:=50.0",
                           "-p", "out:=/truth_tc", "-p", "bytes:=64"])  # fmt: skip
        self.start(stop + [tc + "tc_sink", "--ros-args", "-p", "topics:=1", "-p", "in:=/truth_tc",
                           "-p", "tag:=sink"])  # fmt: skip
        self.start(stop + ["ros2", "run", "demo_nodes_cpp", "talker"], "talker.log")
        self.start(stop + ["ros2", "run", "demo_nodes_cpp", "listener"], "listener.log")
        time.sleep(SETTLE_S)
        rec = subprocess.Popen(
            ["orma", "record", "--method", "preload", "--all", "--kind", "events",
             "--max-duration", str(RECORD_S), "-o", str(self.dir), "--name", "r",
             *OPTIONS[self.options]],
            env=self.env, stdout=open(self.dir / "record.log", "w"), stderr=subprocess.STDOUT,
        )  # fmt: skip
        time.sleep(4.5)  # the restart: gone for 1.5 s, back for the rest
        self.node("pub", "/truth_restart", "str", "re_pub2.json", hz=10, secs=7, name="re_pub")
        rec.wait(timeout=60)
        for p in self.procs:
            if p is not router:
                p.wait(timeout=60)
        if router:  # `ros2 run` and the router under it: the whole session
            os.killpg(router.pid, signal.SIGINT)
            try:
                router.wait(timeout=10)
            except subprocess.TimeoutExpired:
                os.killpg(router.pid, signal.SIGKILL)
                router.wait()


def load(path):
    try:
        with open(path) as f:
            return json.load(f)
    except FileNotFoundError:
        return None


def windows(rec_dir):
    with open(rec_dir / "windows.jsonl") as f:
        ws = [json.loads(line)["snap"] for line in f]
    return ws[1:]  # the first holds what piled up before the recording


def span(ws, real=False):
    key = "t_real_ns" if real else "t_mono_ns"
    return ws[0][key] - ws[0]["window_ns"], ws[-1][key]


def inside(times, s):
    return sum(1 for t in times if s[0] < t <= s[1])


def pid_of(entity):
    return int(entity.split(":")[1])


class Sum(float):
    """A recorded count, and the spans of the windows that had a value: a window without one
    (a process orma had not armed yet) is compared with nothing."""

    def __new__(cls, total, spans, empty):
        x = super().__new__(cls, total)
        x.spans, x.empty = spans, empty
        return x


def recorded(ws, topic, pick):
    """Sum over the windows of `pick(window, topic id)` × window seconds; None if never measured."""
    total, spans, empty = 0.0, [], 0
    for w in ws:
        vals = [pick(w, t["id"]) for t in w["topics"] if t["name"] == topic]
        vals = [v for v in vals if v is not None]
        if vals:
            total += sum(vals) * w["window_ns"] / 1e9
            spans.append((w["t_mono_ns"] - w["window_ns"], w["t_mono_ns"]))
        elif any(t["name"] == topic for t in w["topics"]):
            empty += 1
    return Sum(total, spans, empty) if spans else None


def in_spans(times, spans):
    return sum(1 for t in times for a, b in spans if a < t <= b)


def sub_value(pid, field):
    def pick(w, tid):
        vals = [
            s[field] for s in w["subscriptions"] if s["topic"] == tid and pid_of(s["node"]) == pid
        ]
        vals = [v for v in vals if v is not None]
        return sum(vals) if vals else None

    return pick


def callbacks(pid):
    def pick(w, tid):
        vals = [c["hz"] for c in w["callbacks"] if c.get("topic") == tid and c["kind"] == "sub"
                and c.get("node") and pid_of(c["node"]) == pid and c["hz"] is not None]  # fmt: skip
        return sum(vals) if vals else None

    return pick


def callback_mean(ws, topic, pid):
    n = total = 0.0
    for w in ws:
        tids = {t["id"] for t in w["topics"] if t["name"] == topic}
        for c in w["callbacks"]:
            if (
                c.get("topic") in tids
                and c.get("node")
                and pid_of(c["node"]) == pid
                and c["duration"]
            ):
                n += c["duration"]["n"]
                total += c["duration"]["n"] * c["duration"]["mean_ns"]
    return total / n if n else None


def process_cpu(ws, pid):
    vals = [(p["cpu_pct"], w["window_ns"]) for w in ws for p in w["processes"]
            if p["pid"] == pid and not p["exited"] and p["cpu_pct"] is not None]  # fmt: skip
    return sum(v * n for v, n in vals) / sum(n for _, n in vals) if vals else None, vals


def truth_cpu(samples, s):
    """The node's CPU % over `s` from its own samples nearest the edges."""
    inner = [x for x in samples if s[0] <= x[0] <= s[1]]
    if len(inner) < 2:
        return None
    (t0, c0), (t1, c1) = inner[0], inner[-1]
    return (c1 - c0) * 100 / (t1 - t0)


def log_times(path, word):
    """Real-time seconds of the log lines with `word` ({time} {message} format)."""
    out = []
    for line in open(path, errors="replace"):
        m = re.match(r"(\d+\.\d+) (.*)", line)
        if m and word in m[2]:
            out.append(int(float(m[1]) * 1e9))
    return out


def sink_rows(path):
    rows = []
    for line in open(path).readlines()[1:]:
        seq, pub, recv = map(int, line.split(","))
        rows.append((seq, pub, recv))
    return rows


def event_counts(rec_dir, pids):
    names = {}
    header = (
        Path(get_package_prefix("orma_preload")) / "include/orma_preload/orma_preload/orma_events.h"
    )
    if not header.exists():
        header = Path(get_package_prefix("orma_preload")) / "include/orma_preload/orma_events.h"
    for m in re.finditer(r"#define ORMA_EV_(\w+) (\d+)", header.read_text()):
        names[int(m[2])] = m[1]
    counts = {p: Counter() for p in pids}
    for path in sorted(glob.glob(str(rec_dir / "events" / "*.ormaev"))):
        b = open(path, "rb").read()
        at = 16
        while at + 24 <= len(b):
            pid, _tid, ev, length, _flags, _t = struct.unpack_from("<IIHHIQ", b, at)
            name = names.get(ev, str(ev))
            if pid in counts and name in EVENT_TYPES:
                if name == "RMW_TAKE":
                    taken = struct.unpack_from("<I", b, at + 24 + 32)[0]
                    if not taken:
                        name = "RMW_TAKE_EMPTY"
                counts[pid][name] += 1
            at += 8 + length
    return counts


class Result:
    def __init__(self):
        self.values, self.failed = {}, []

    def put(self, key, rec, truth, ok, note=""):
        self.values[key] = {"rec": rec, "truth": truth, "ok": ok, "note": note}
        if ok is False:
            self.failed.append(key)

    def count(self, key, rec, times, note=""):
        """`times`: the truth's events, counted in the windows `rec` has a value in."""
        if rec is None or times is None:
            self.put(key, rec and round(rec, 1), None, None, note)
            return
        truth = in_spans(times, rec.spans)
        if rec.empty:
            note = f"{rec.empty} windows without a value {note}".strip()
        self.put(key, round(rec, 1), truth, within(rec, truth, COUNT), note)


def judge(case, out):
    d = case.dir
    rec_dir = d / "r"
    ws = windows(rec_dir)
    s = span(ws)
    nodes = {name: load(d / f"{name}.json") for name in
             ("u8_pub", "u8_sub", "str_pub", "str_sub", "re_pub1", "re_pub2", "re_sub",
              "burst_pub", "burst_sub")}  # fmt: skip
    missing = [k for k, v in nodes.items() if v is None]
    if missing:
        out.put("nodes", None, None, False, f"no self-report from {missing}")
        return
    pub = lambda w, tid: next(t["pub_hz"] for t in w["topics"] if t["id"] == tid)  # noqa: E731
    for name, pubs, sub in (("u8", ["u8_pub"], "u8_sub"), ("str", ["str_pub"], "str_sub"),
                            ("restart", ["re_pub1", "re_pub2"], "re_sub"),
                            ("burst", ["burst_pub"], "burst_sub")):  # fmt: skip
        topic = f"/truth_{name}"
        pub_times = [t for p in pubs for t in nodes[p]["starts"]]
        published, taken = inside(pub_times, s), inside(nodes[sub]["starts"], s)
        out.count(f"{name}.published", recorded(ws, topic, pub), pub_times)
        takes = recorded(ws, topic, sub_value(nodes[sub]["pid"], "recv_hz"))
        out.count(f"{name}.taken", takes, nodes[sub]["starts"])
        if name != "burst":
            out.count(
                f"{name}.callbacks",
                recorded(ws, topic, callbacks(nodes[sub]["pid"])),
                nodes[sub]["starts"],
            )
        if name == "burst":
            mine = [x for w in ws for x in w["subscriptions"]
                    if pid_of(x["node"]) == nodes[sub]["pid"] and x["lost"] is not None]  # fmt: skip
            lost = sum(x["lost"] for x in mine) if mine else None
            by = sorted({x.get("lost_by") for w in ws for x in w["subscriptions"]
                         if pid_of(x["node"]) == nodes[sub]["pid"] and x.get("lost_by")})  # fmt: skip
            truth = published - taken
            if lost is None:
                ok = None
            elif by == ["sequence"]:
                ok = within(lost, truth, SEQUENCE_LOSS)
            else:
                late = 200 * PAIRING_S
                ok = (
                    truth - late - SEQUENCE_LOSS[0]
                    <= lost
                    <= truth + SEQUENCE_LOSS[0] + 0.03 * truth
                )
            out.put("burst.lost", lost, truth, ok, "by " + ",".join(by))
    mean = callback_mean(ws, "/truth_u8", nodes["u8_sub"]["pid"])
    truth = [
        x
        for t, x in zip(nodes["u8_sub"]["starts"], nodes["u8_sub"]["durations"])
        if s[0] < t <= s[1]
    ]
    truth = sum(truth) / len(truth) if truth else None
    ok = None if mean is None or truth is None else within(mean, truth, DURATION)
    out.put("u8.callback_mean_ns", mean and round(mean), truth and round(truth), ok)
    for role in ("u8_pub", "u8_sub"):
        rec, _ = process_cpu(ws, nodes[role]["pid"])
        truth = truth_cpu(nodes[role]["cpu"], s)
        ok = None if rec is None or truth is None else within(rec, truth, CPU)
        out.put(f"{role}.cpu_pct", rec and round(rec, 2), truth and round(truth, 2), ok)
    # The subscriber that exited: marked exited once, and no takes after.
    gone = [
        w for w in ws for p in w["processes"] if p["pid"] == nodes["str_sub"]["pid"] and p["exited"]
    ]
    out.put("str_sub.exited", bool(gone), True, bool(gone))
    rows = sink_rows(d / "sink_t0.csv") if (d / "sink_t0.csv").exists() else []
    # The sink keeps each message's publish time: reliable at 50 Hz, it takes every one.
    out.count("tc.published", recorded(ws, "/truth_tc0", pub), [p for _, p, _ in rows] or None)
    sink_pid = next(
        (p["pid"] for w in ws for p in w["processes"] if p["comm"].startswith("tc_sink")), None
    )
    if sink_pid:
        out.count("tc.taken", recorded(ws, "/truth_tc0", sub_value(sink_pid, "recv_hz")),
                  [r for _, _, r in rows] or None)  # fmt: skip
    offset = ws[0]["t_real_ns"] - ws[0]["t_mono_ns"]  # the logs carry the real-time clock
    mono = lambda times: [t - offset for t in times]  # noqa: E731
    out.count("chatter.published", recorded(ws, "/chatter", pub),
              mono(log_times(d / "talker.log", "Publishing")))  # fmt: skip
    out.count("chatter.taken", recorded(ws, "/chatter", lambda w, tid: sum(
        x["recv_hz"] for x in w["subscriptions"] if x["topic"] == tid and x["recv_hz"] is not None) or None),
        mono(log_times(d / "listener.log", "I heard")))  # fmt: skip
    # The report built from the recording: the same sums, the restart in one row.
    rec = report.build(str(rec_dir))
    with open(rec_dir / "meta.json") as f:
        page = report.page_data(rec, json.load(f))
    secs = [w["window_ns"] / 1e9 for w in ws]
    t = next((t for t in page["topics"] if t["name"] == "/truth_u8"), None)
    rec_sum = recorded(ws, "/truth_u8", pub)
    page_sum = None if t is None else sum(h * x for h, x in zip(t["hz"], secs) if h is not None)
    # The page rounds each rate to 0.1 Hz.
    out.put("report.u8.published", page_sum and round(page_sum, 1), rec_sum and round(rec_sum, 1),
            None if page_sum is None or rec_sum is None
            else abs(page_sum - rec_sum) <= 0.05 * sum(secs) + 1e-6)  # fmt: skip
    pids = (nodes["re_pub1"]["pid"], nodes["re_pub2"]["pid"])
    merged = [r["runs"] for r in page["restarts"] if {x[0] for x in r["runs"]} == set(pids)]
    out.put("report.restart_one_row", bool(merged), True, bool(merged))
    # Another orma-collectd of this user holding a node's file hides that node.
    held = sorted(
        {p["pid"] for w in ws for p in w["agent"]["probes_missing"] if p["point"] == "shm_reader"}
    )
    out.put("no_file_held", held, [], not held, "held by another reader" if held else "")
    found, _ = consistency.check(str(rec_dir))
    out.put("consistency", [f["rule"] + " " + f["entity"] for f in found][:5], [], not found)
    counts = event_counts(rec_dir, [nodes[r]["pid"] for r in ("u8_pub", "u8_sub", "burst_pub")])
    out.events = {}
    for role in ("u8_pub", "u8_sub", "burst_pub"):
        c = counts[nodes[role]["pid"]]
        ref = c["RCL_PUBLISH"] if role.endswith("pub") else c["CALLBACK_START"]
        out.events[role] = {k: round(v / ref, 3) if ref else None for k, v in sorted(c.items())}


def run(args):
    root = Path(args.keep or tempfile.mkdtemp(prefix="orma_truth_"))
    result = {"cases": {}, "events": {}}
    failed = []
    for rmw in args.rmw or RMWS:
        for options in args.options or list(OPTIONS):
            case = Case(rmw, options, args.domain, root)
            print(f"{rmw} {options} ...", flush=True)
            case.run()
            out = Result()
            out.events = {}
            try:
                judge(case, out)
            except Exception as e:  # noqa: BLE001 - one case's error is that case's failure
                out.put("judge", None, None, False, repr(e))
            name = f"{rmw}.{options}"
            result["cases"][name] = out.values
            result["events"][name] = out.events
            for key in out.failed:
                v = out.values[key]
                failed.append(f"{name} {key}: recorded {v['rec']} truth {v['truth']} {v['note']}")
    with open(args.out, "w") as f:
        json.dump(result, f, indent=1)
    for line in failed:
        print("FAIL " + line)
    print(f"{len(failed)} failed; cases in {root}")
    return 1 if failed else 0


def differences(a, b):
    """(case, key, text) of each disagreement between two `run` outputs."""
    out = []
    for case in sorted(set(a["cases"]) | set(b["cases"])):
        va, vb = a["cases"].get(case, {}), b["cases"].get(case, {})
        for key in sorted(set(va) | set(vb)):
            x, y = va.get(key), vb.get(key)
            if x is None or y is None:
                out.append((case, key, "only on one"))
            elif (x["rec"] is None) != (y["rec"] is None):
                out.append((case, key, f"null on one: {x['rec']} / {y['rec']}"))
            elif x["ok"] != y["ok"]:
                out.append((case, key, f"in tolerance on one: {x['ok']} / {y['ok']}"))
        ea, eb = a["events"].get(case, {}), b["events"].get(case, {})
        for role in sorted(set(ea) | set(eb)):
            ra, rb = ea.get(role, {}), eb.get(role, {})
            for k in sorted(set(ra) | set(rb)):
                x, y = ra.get(k), rb.get(k)
                if x is None or y is None or abs(x - y) > EVENT_SHARE * max(abs(x), abs(y)):
                    out.append((case, f"events.{role}.{k}", f"{x} / {y}"))
    return out


def compare(args):
    a, b = load(args.a), load(args.b)
    allowed = load(args.allowed) if args.allowed else []
    used = set()
    bad = []
    for case, key, text in differences(a, b):
        hit = next((i for i, e in enumerate(allowed)
                    if fnmatch.fnmatch(case, e["case"]) and fnmatch.fnmatch(key, e["key"])), None)  # fmt: skip
        if hit is None:
            bad.append(f"{case} {key}: {text}")
        else:
            used.add(hit)
            print(f"allowed {case} {key}: {text} ({allowed[hit]['reason']})")
    for i, e in enumerate(allowed):
        if i not in used:
            bad.append(f"stale allowed difference {e['case']} {e['key']}: no such difference")
    for line in bad:
        print("FAIL " + line)
    print(f"{args.a} against {args.b}: {len(bad)} failed")
    return 1 if bad else 0


def main():
    p = argparse.ArgumentParser()
    sub = p.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("run")
    r.add_argument("out")
    r.add_argument("--rmw", action="append", choices=RMWS)
    r.add_argument("--options", action="append", choices=list(OPTIONS))
    r.add_argument("--domain", type=int, default=91)
    r.add_argument("--keep", help="the cases' directory, kept")
    c = sub.add_parser("compare")
    c.add_argument("a")
    c.add_argument("b")
    c.add_argument("--allowed", default=str(HERE / "truth_allowed.json"))
    args = p.parse_args()
    return run(args) if args.cmd == "run" else compare(args)


if __name__ == "__main__":
    sys.exit(main())
