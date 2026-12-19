"""An rclpy node with known callback counts for nodes.py, the Python twin of node.cpp: after
rclpy.init it waits for a line on stdin, then timer t1 (2 ms) fires T1 times and publishes, the
subscription takes each, and the service answers SRV calls. t1 also publishes a type with a uint8[]
to a subscription and a serialized one. Prints the counts as JSON."""

import json
import sys
import time

import rclpy
from rclpy.executors import SingleThreadedExecutor
from std_msgs.msg import Header, UInt8MultiArray
from std_srvs.srv import Trigger

T1 = 100
SRV = 20


def main():
    rclpy.init()
    sys.stdin.readline()
    node = rclpy.create_node("orma_test_py")
    counts = {"t1": 0, "sub": 0, "bytes": 0, "raw": 0, "srv": 0}
    pub = node.create_publisher(Header, "/orma_test/chatter", 10)
    bytes_pub = node.create_publisher(UInt8MultiArray, "/orma_test/bytes", 100)

    def on_message(msg):
        counts["sub"] += 1

    def on_bytes(msg):
        counts["bytes"] += 1

    def on_raw(msg):
        counts["raw"] += 1

    def on_timer():
        h = Header()
        h.stamp.sec = 1000 + counts["t1"]
        h.stamp.nanosec = 7
        counts["t1"] += 1
        pub.publish(h)
        bytes_pub.publish(UInt8MultiArray())
        if counts["t1"] == T1:
            timer.cancel()

    def on_trigger(request, response):
        counts["srv"] += 1
        response.success = True
        return response

    node.create_subscription(Header, "/orma_test/chatter", on_message, 10)
    node.create_subscription(UInt8MultiArray, "/orma_test/bytes", on_bytes, 100)
    node.create_subscription(UInt8MultiArray, "/orma_test/bytes", on_raw, 100, raw=True)
    while bytes_pub.get_subscription_count() < 2:
        time.sleep(0.01)
    timer = node.create_timer(0.002, on_timer)
    node.create_service(Trigger, "/orma_test/trigger", on_trigger)
    client = node.create_client(Trigger, "/orma_test/trigger")
    executor = SingleThreadedExecutor()
    executor.add_node(node)
    while min(counts[k] for k in ("t1", "sub", "bytes", "raw")) < T1:
        executor.spin_once(timeout_sec=0.1)
    client.wait_for_service()
    for _ in range(SRV):
        executor.spin_until_future_complete(client.call_async(Trigger.Request()))
    print(json.dumps(counts), flush=True)
    node.destroy_node()
    rclpy.shutdown()


if __name__ == "__main__":
    main()
