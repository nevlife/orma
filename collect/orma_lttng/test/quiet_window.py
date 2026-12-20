#!/usr/bin/env python3
"""session.quiet: two methods stamp each call 3 us apart, and a window edge between the two stamps
of one call counts it in one method only until quiet moves the edge into a gap."""

import sys

import session

# A call every 1 ms; method b stamps each 3 us after method a.
calls = [i * 1_000_000 for i in range(1, 10)]
a = [(t, "orma:callback_start") for t in calls]
b = [(t + 3_000, "orma:callback_start") for t in calls]
window = (3_001_000, 8_500_000)
failed = []
if session.in_window(a, window) == session.in_window(b, window):
    failed.append("the start splits no call: the case tests nothing")
moved = session.quiet(window, a, b, span=1_200_000)
if session.in_window(a, moved) != session.in_window(b, moved):
    failed.append(f"quiet {moved} still splits a call")
# The widest gaps within 1.2 ms: 2.003 to 3 ms for the start, 8.003 to 9 ms for the end.
if moved != (2_501_500, 8_501_500):
    failed.append(f"quiet moved the window to {moved}")
if failed:
    sys.exit("FAILED: " + "; ".join(failed))
print("ok")
