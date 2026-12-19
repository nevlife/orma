#!/usr/bin/env python3
"""Runs the caller under LD_PRELOAD=liborma_lttng.so in a private LTTng session and fails unless
every orma and flux event the caller expects arrives exactly as often, the stamps and handles
come through, and each ROS event also arrives as a ros2 event as often: from libtracetools where it
has LTTng (Jazzy), from liborma_lttng.so where it has not (Humble). Given the stubs, also spans
(each end keyed as its begin, the name on the begin) and the timed CUDA and DDS calls.

    lttng_events.py LIBRARY CALLER [CUDA_STUB DDS_STUB]
"""

import sys
import tempfile
from pathlib import Path

import session

# The orma events with a ros2 twin; the twin of rmw_publish_rcl is ros2:rmw_publish.
ROS2 = {
    "rcl_init", "rcl_node_init", "rmw_publisher_init", "rcl_publisher_init", "rclcpp_publish",
    "rcl_publish", "rmw_publish_rcl", "rmw_subscription_init", "rcl_subscription_init",
    "rclcpp_subscription_init", "rclcpp_subscription_callback_added", "rmw_take", "rcl_take",
    "rclcpp_take", "rcl_service_init", "rclcpp_service_callback_added", "rcl_client_init",
    "rcl_timer_init", "rclcpp_timer_callback_added", "rclcpp_timer_link_node",
    "rclcpp_callback_register", "callback_start", "callback_end",
    "rclcpp_executor_get_next_ready", "rclcpp_executor_wait_for_work", "rclcpp_executor_execute",
}  # fmt: skip
STAMP = 1700000000 | 5 << 32


def main():
    lib, caller, stubs = sys.argv[1], sys.argv[2], sys.argv[3:]
    failed = []
    with session.daemon() as env, tempfile.TemporaryDirectory() as tmp:
        trace = Path(tmp) / "trace"
        with session.session(env, trace, "orma:*,flux:*,ros2:*"):
            run = session.subprocess.run(
                [caller, *stubs], env=dict(env, LD_PRELOAD=lib), capture_output=True, text=True
            )
        if run.returncode != 0:
            sys.exit(f"the caller failed: {run.stderr}")
        got = list(session.events(trace))
    kinds = session.count(got)
    want = {e: int(n) for e, n in (line.split() for line in run.stdout.splitlines())}
    for event, n in want.items():
        if kinds[event] != n:
            failed.append(f"{event}: {kinds[event]} events, want {n}")
        name = event.split(":")[1]
        if event.startswith("orma:") and name in ROS2:
            twin = "ros2:rmw_publish" if name == "rmw_publish_rcl" else f"ros2:{name}"
            # The caller calls ros_trace_rmw_take itself as often as the stub takes.
            if kinds[twin] != n:
                failed.append(f"{twin}: {kinds[twin]} events, want {n}")
    unexpected = {k for k in kinds if k.split(":")[0] in ("orma", "flux")} - set(want)
    if unexpected:
        failed.append(f"unexpected events {sorted(unexpected)}")

    def words(name):
        return [[int(w, 16) for w in f["p"]] for k, f in got if k == f"orma:{name}"]

    # orma's take is the stub rmw call's return, whose message is the caller's buffer.
    if stubs and [(w[0], w[2], w[3], w[4]) for w in words("rmw_take")] != [(0x5250, 77, 0, 1)] * 3:
        failed.append(f"rmw_take {words('rmw_take')}")
    # The stub publish call's return: the caller's publisher, a real time and a duration.
    if stubs and any(w[0] != 0x5150 or w[3] <= 0 or w[5] != 0 for w in words("rmw_publish_ret")):
        failed.append(f"rmw_publish_ret {words('rmw_publish_ret')}")
    if any(w[2] != STAMP for w in words("rcl_publish")):
        failed.append("rcl_publish stamps")
    if [w[0] for w in words("callback_start")] != [0x1001, 0x1002, 0x1003]:
        failed.append(f"callback_start handles {words('callback_start')}")
    nodes = [f for k, f in got if k == "orma:rcl_node_init"]
    if any((f["s0"], f["s1"]) != ('"node"', '"/ns"') for f in nodes):
        failed.append(f"rcl_node_init strings {nodes}")
    begins = [(f["s0"], int(f["p"][0], 16)) for k, f in got if k == "orma:span_begin"]
    ends = sorted(w[0] for w in words("span_end"))
    if stubs and (
        {n for n, _ in begins} != {'"outer"', '"inner"'} or sorted(k for _, k in begins) != ends
    ):
        failed.append(f"span begins {begins}, ends {ends}")
    # duration, bytes, then api and result in one word, dst, src, sides: a 64-byte host-to-device
    # copy (2, device dst and host src), a stream sync (4).
    cuda = sorted((w[1], w[2], w[5]) for w in words("cuda_call"))
    if stubs and cuda != sorted([(64, 2, 0x12), (0, 4, 0)] * 3):
        failed.append(f"cuda_call bytes, api and sides {cuda}")
    if stubs and sorted(w[0] for w in words("dds_write")) != sorted([0x1234, 0xBEEF] * 3):
        failed.append(f"dds_write writers {words('dds_write')}")
    # handle, duration, then op and ret in one word, taken and pad in one word.
    rmw = sorted((w[0], w[2] & 0xFFFFFFFF, w[3] & 0xFFFFFFFF) for w in words("rmw_call"))
    if stubs and rmw != sorted([(0x5150, 0, 0), (0x5250, 1, 1)] * 3):
        failed.append(f"rmw_call handles, ops and taken {rmw}")
    # object, then kind and count in one word.
    loss = [(w[0], w[1]) for w in words("dds_loss")]
    if stubs and loss != [(0xA000, 2 << 32)] * 3:
        failed.append(f"dds_loss objects, kinds and counts {loss}")
    if stubs and [w[0] for w in words("dds_reader")] != [0xA100] * 3:
        failed.append(f"dds_reader objects {words('dds_reader')}")
    # object, then kind and pad in one word; the topic.
    topics = [f["s0"] for k, f in got if k == "orma:dds_endpoint"]
    endpoints = [(w[0], w[1], t) for w, t in zip(words("dds_endpoint"), topics)]
    if stubs and endpoints != [(0xD000, 3, '"rt/big"')] * 3:
        failed.append(f"dds_endpoint objects, kinds and topics {endpoints}")
    if stubs and [(w[0], w[1]) for w in words("dds_sample")] != [(0xD000, 7)] * 3:
        failed.append(f"dds_sample objects and sequence numbers {words('dds_sample')}")
    # handle, depth, then history and reliability in one word, durability and pad in one word.
    if stubs and words("rmw_qos") != [[0x5250, 5, 2 << 32 | 1, 1]] * 3:
        failed.append(f"rmw_qos {words('rmw_qos')}")
    if stubs and words("rmw_take_seq") != [[0x5250, n, 0x61, 0x62] for n in (1, 2, 3)]:
        failed.append(f"rmw_take_seq {words('rmw_take_seq')}")
    if any(f.get("vpid") is None or f.get("vtid") is None for _, f in got):
        failed.append("an event without the vpid and vtid contexts")
    print(dict(kinds))
    if failed:
        sys.exit("FAILED:\n" + "\n".join(failed))
    print("ok")


main()
