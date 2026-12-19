#!/usr/bin/env python3
"""Cyclone DDS numbers no take (rmw_cyclonedds gives no publication sequence number); the shim reads
the writer's number from each sample another process sent (design 20.18.2). A publisher in its own
process sends 300 counted messages at 500 Hz to a depth 1 subscriber under the shim, whose callback
sleeps, so most are overwritten. Fails unless every take has a number from one writer and the
numbers skip exactly where the counters the subscriber saw skip.

    cyclone_seq.py READER PRELOAD EVENTS_H
"""

import os
import re
import subprocess
import sys
from collections import defaultdict
from pathlib import Path

PUB = """import rclpy, sys, time
from std_msgs.msg import UInt64
rclpy.init(); node = rclpy.create_node("seq_pub")
pub = node.create_publisher(UInt64, "/orma_test/seq", 10)
while pub.get_subscription_count() < 1: time.sleep(0.01)
time.sleep(0.5)
for i in range(300):
    pub.publish(UInt64(data=i)); time.sleep(0.002)
time.sleep(1.0)"""

SUB = """import rclpy, sys, time
from rclpy.qos import QoSProfile
from std_msgs.msg import UInt64
rclpy.init(); node = rclpy.create_node("seq_sub")
seen = []
def cb(m):
    seen.append(m.data); time.sleep(0.01)
node.create_subscription(UInt64, "/orma_test/seq", cb, QoSProfile(depth=1))
sys.stdin.readline()
end = time.time() + 5
while time.time() < end: rclpy.spin_once(node, timeout_sec=0.1)
print(" ".join(map(str, seen)), flush=True)"""


def main():
    reader, preload, events_h = sys.argv[1:4]
    ev = {m[1].lower(): int(m[2]) for m in re.finditer(r"#define ORMA_EV_(\w+) (\d+)",
                                                       Path(events_h).read_text())}  # fmt: skip
    env = dict(os.environ, RMW_IMPLEMENTATION="rmw_cyclonedds_cpp",
               ROS_DOMAIN_ID=str(40 + os.getpid() % 50), ROS_AUTOMATIC_DISCOVERY_RANGE="LOCALHOST")  # fmt: skip
    sub = subprocess.Popen([sys.executable, "-c", SUB], env=dict(env, LD_PRELOAD=preload),
                           stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)  # fmt: skip
    shm = subprocess.Popen([reader, str(sub.pid), "16"], stdout=subprocess.PIPE, text=True)
    if shm.stdout.readline() != "A\n":
        sub.kill()
        sys.exit(f"the reader did not arm: {shm.wait()}")
    sub.stdin.write("go\n")
    sub.stdin.flush()
    pub = subprocess.Popen([sys.executable, "-c", PUB], env=env)
    out, _ = sub.communicate(timeout=60)
    dump, _ = shm.communicate(timeout=30)
    pub.wait(timeout=30)
    seen = [int(x) for x in out.split()]
    records = defaultdict(list)
    for line in dump.splitlines():
        f = line.split()
        if f[0] == "R" and len(f) > 6:
            records[int(f[3])].append(bytes.fromhex(f[6]))
    seqs = [int.from_bytes(b[8:16], "little") for b in records[ev["rmw_take_seq"]]]
    writers = {b[16:32] for b in records[ev["rmw_take_seq"]]}
    failed = []
    if len(seen) < 10 or seen[-1] - seen[0] + 1 == len(seen):
        failed.append(f"no forced loss: {len(seen)} taken of {seen[:1]}..{seen[-1:]}")
    if len(seqs) != len(seen) or len(writers) != 1:
        failed.append(f"{len(seqs)} numbers from {len(writers)} writers for {len(seen)} takes")
    elif [b - a for a, b in zip(seqs, seqs[1:])] != [b - a for a, b in zip(seen, seen[1:])]:
        failed.append("the numbers skip elsewhere than the counters")
    if failed:
        sys.exit("cyclone_seq: " + "; ".join(failed))
    print(f"cyclone_seq: ok, {len(seen)} taken, {seen[-1] - seen[0] + 1 - len(seen)} skipped")


if __name__ == "__main__":
    main()
