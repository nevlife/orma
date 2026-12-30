"""`orma compare`: two groups of recordings of the same chains, by the summaries of orma-analyze.

The same code differs from launch to launch, so a run gives one value and a group its median and
range over the runs. `None` is not measured. It states values and judges nothing."""

import json
import os
import statistics
import subprocess

from orma_client import OrmaError

QUANTILES = ("p50_ns", "p99_ns")
SIDES = ("before", "after")


def recordings(path):
    """`path`, or every recording under it: `orma record -o DIR` puts each run in DIR."""

    def is_one(d):
        return os.path.isfile(os.path.join(d, "meta.json"))

    if is_one(path):
        return [os.path.realpath(path)]
    under = sorted(e.path for e in os.scandir(path) if is_one(e.path))
    if not under:
        raise OrmaError(f"{path}: no recording in this directory")
    return [os.path.realpath(d) for d in under]


def groups(before, after):
    """The recordings of each side; one given twice would count as two runs."""
    sides = [[r for path in paths for r in recordings(path)] for paths in (before, after)]
    seen = set()
    for r in sides[0] + sides[1]:
        if r in seen:
            raise OrmaError(f"{r}: given twice")
        seen.add(r)
    return sides


def summarize(recording, chains, latest_nodes=()):
    options = [a for spec in chains for a in ("--chain", spec)]
    options += [a for node in latest_nodes for a in ("--latest-node", node)]
    argv = ["orma-analyze", recording, "--summary", "--json", *options]
    done = subprocess.run(argv, stdout=subprocess.PIPE, text=True)
    if done.returncode != 0:
        raise OrmaError(f"{recording}: orma-analyze failed")
    return json.loads(done.stdout)


def _total(values):
    """The sum of those with a value, None without any."""
    known = [v for v in values if v is not None]
    return sum(known) if known else None


def _over_runs(values):
    known = [v for v in values if v is not None]
    if not known:
        return {"runs": 0, "median": None, "min": None, "max": None}
    middle = round(statistics.median(known))
    return {"runs": len(known), "median": middle, "min": min(known), "max": max(known)}


def _difference(before, after):
    b, a = before["median"], after["median"]
    known = b is not None and a is not None
    # The range of one run is that run, which says nothing about how runs differ.
    ranged = before["runs"] > 1 and after["runs"] > 1
    return {
        "before": before,
        "after": after,
        "diff_ns": a - b if known else None,
        "diff_pct": round((a - b) * 100 / b, 1) if known and b else None,
        "ranges_overlap": before["min"] <= after["max"] and after["min"] <= before["max"]
        if ranged
        else None,
    }


def _chains(sides):
    """Matched by name, mode and topics: another path under the same name is another chain."""

    def key(c):
        steps = tuple((s["step"], s["topic"]) for s in c["steps"])
        return c["name"], c["mode"], c["source"], steps

    per_side = [[{key(c): c for c in run["chains"]} for run in runs] for runs in sides]
    out = []
    for k in dict.fromkeys(k for runs in per_side for run in runs for k in run):
        found = [[run[k] for run in runs if k in run] for runs in per_side]
        steps = []
        for i, (step, topic) in enumerate(k[3]):
            rows = [[c["steps"][i] for c in side] for side in found]
            entry = {"step": step, "topic": topic}
            entry["n"] = {name: _total(r["n"] for r in side) for name, side in zip(SIDES, rows)}
            for q in QUANTILES:
                entry[q] = _difference(*(_over_runs([r[q] for r in side]) for side in rows))
            steps.append(entry)
        chain = {"name": k[0], "mode": k[1], "source": k[2]}
        for count in ("complete", "broken"):
            chain[count] = {
                name: _total(c[count] for c in side) for name, side in zip(SIDES, found)
            }
        out.append({**chain, "steps": steps})
    return out


def _group(runs):
    losses = [run["subscription_loss"] for run in runs]
    return {
        "runs": [
            {
                "recording": run["recording"],
                "state": run["measurement"]["state"],
                "events_lost": run["measurement"]["events_lost"]["total"],
                "not_measured": [m["item"] for m in run["measurement"]["not_measured"]],
                "options_off": run["measurement"]["options_off"],
                "host_cpu_pct": run["cpu"]["host_pct"],
                "cpus_over_90_pct": run["cpu"]["cpus_over_90_pct"],
            }
            for run in runs
        ],
        "subscription_loss": {
            "lost": _total(loss["lost"] for loss in losses),
            "measured": sum(loss["measured"] for loss in losses),
            "subscriptions": sum(loss["subscriptions"] for loss in losses),
        },
    }


def compare(before, after):
    """The comparison of two lists of `orma-analyze --summary --json` values."""
    body = {name: _group(runs) for name, runs in zip(SIDES, (before, after))}
    off = [set(run["measurement"]["options_off"]) for run in before + after]
    # Options cost the observed processes, so runs that differ in them differ in more than the code.
    body["options_differ"] = sorted(set.union(*off) - set.intersection(*off))
    body["chains"] = _chains((before, after))
    return body


def _ms(value, sign=""):
    return "-" if value is None else f"{value / 1e6:{sign}.3f}"


def _cell(side):
    return f"{_ms(side['median'])} [{_ms(side['min'])}, {_ms(side['max'])}] {side['runs']}"


def _pair(counts):
    return " -> ".join("-" if counts[s] is None else str(counts[s]) for s in SIDES)


def show(body, table):
    for c in body["chains"]:
        print(
            f"\nchain {c['name']} ({c['mode']}) from {c['source']}: complete "
            f"{_pair(c['complete'])}, broken {_pair(c['broken'])}"
        )
        rows = []
        for s in c["steps"]:
            for q in QUANTILES:
                d = s[q]
                pct = "-" if d["diff_pct"] is None else f"{d['diff_pct']:+.1f}%"
                overlap = {None: "-", True: "yes", False: "no"}[d["ranges_overlap"]]
                rows.append(
                    [f"{s['step']} {s['topic']}", q[:3], _pair(s["n"])]
                    + [_cell(d["before"]), _cell(d["after"])]
                    + [_ms(d["diff_ns"], "+"), pct, overlap]
                )
        table(
            "median [min, max] of the runs' values, ms, and the runs with a value",
            ["step", "of", "n", "before", "after", "diff", "diff %", "ranges overlap"],
            rows,
        )
    print()
    for name in SIDES:
        g = body[name]
        loss = g["subscription_loss"]
        lost = "-" if loss["lost"] is None else loss["lost"]
        print(
            f"{name}: {len(g['runs'])} runs, {sum(r['events_lost'] for r in g['runs'])} events "
            f"lost; {lost} messages lost, counted for {loss['measured']} of "
            f"{loss['subscriptions']} subscriptions"
        )
        for r in g["runs"]:
            missing = ", ".join(dict.fromkeys(r["not_measured"])) or "-"
            host = "-" if r["host_cpu_pct"] is None else f"{r['host_cpu_pct']:.0f}"
            print(
                f"  {r['recording']}: {r['state']}; host CPU {host} % of one, "
                f"{r['cpus_over_90_pct']} CPUs over 90 %; not measured: {missing}"
            )
    if body["options_differ"]:
        print(f"recorded with different options: {' '.join(body['options_differ'])}")
