#!/usr/bin/env python3
"""A node that does known work and writes what it did to OUT.json when it ends.

    truth_node.py pub|sub TOPIC TYPE OUT [--hz HZ] [--secs S] [--burn MS] [--sleep MS] [--depth N]

TYPE is u8 (std_msgs/UInt8MultiArray of 1000 bytes) or str (std_msgs/String). A publisher
publishes at HZ and spends BURN ms of thread CPU after each publish; a subscriber spends BURN ms of
CPU and then sleeps SLEEP ms in each callback. OUT.json holds the pid, the CLOCK_MONOTONIC ns of
each publish (taken right before it) or callback start, each callback's duration and the process's
CPU time sampled every 100 ms."""

import argparse
import json
import os
import time

import rclpy
from rclpy.qos import QoSProfile
from std_msgs.msg import String, UInt8MultiArray


def burn(ms):
    end = time.thread_time() + ms / 1e3
    while time.thread_time() < end:
        pass


def main():
    a = argparse.ArgumentParser()
    a.add_argument("role", choices=["pub", "sub"])
    a.add_argument("topic")
    a.add_argument("type", choices=["u8", "str"])
    a.add_argument("out")
    a.add_argument("--hz", type=float, default=10.0)
    a.add_argument("--secs", type=float, default=10.0)
    a.add_argument("--burn", type=float, default=0.0)
    a.add_argument("--sleep", type=float, default=0.0)
    a.add_argument("--depth", type=int, default=10)
    a.add_argument("--name", default="truth", help="the node name; a restart keeps it")
    args = a.parse_args()
    kind = UInt8MultiArray if args.type == "u8" else String
    rclpy.init()
    node = rclpy.create_node(args.name)
    starts, durations = [], []
    qos = QoSProfile(depth=args.depth)
    if args.role == "pub":
        msg = kind()
        if args.type == "u8":
            msg.data = bytes(1000)
        else:
            msg.data = "x" * 64
        pub = node.create_publisher(kind, args.topic, qos)

        def tick():
            starts.append(time.monotonic_ns())
            pub.publish(msg)
            burn(args.burn)

        node.create_timer(1.0 / args.hz, tick)
    else:

        def callback(_):
            t = time.monotonic_ns()
            starts.append(t)
            burn(args.burn)
            time.sleep(args.sleep / 1e3)
            durations.append(time.monotonic_ns() - t)

        node.create_subscription(kind, args.topic, callback, qos)
    t0 = time.monotonic()
    cpu = []  # (CLOCK_MONOTONIC ns, process CPU ns), every 100 ms or more
    while time.monotonic() - t0 < args.secs:
        rclpy.spin_once(node, timeout_sec=0.05)
        now = time.monotonic_ns()
        if not cpu or now - cpu[-1][0] >= 100_000_000:
            cpu.append((now, time.process_time_ns()))
    out = {"pid": os.getpid(), "role": args.role, "topic": args.topic, "starts": starts,
           "durations": durations, "cpu": cpu}  # fmt: skip
    with open(args.out + ".tmp", "w") as f:
        json.dump(out, f)
    os.replace(args.out + ".tmp", args.out)


if __name__ == "__main__":
    main()
