//! `--summary`: the chains, the slowest callbacks, the losses, where the CPU time went and what the
//! numbers rest on, in a few KB. `null` is not measured, 0 a measured zero. It states values and no cause.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use orma_proto::msg::{ChainMode, ChainSpec, RecordMeta, RecordOptions, RecordState, WindowLine};
use serde_json::{Value, json};

use super::{CALLBACK, CHAIN, CHAIN_FIRST, Row, Tables, View, topic_name, us};

/// Rows of each list, and topics named in one entry.
const TOP: usize = 5;
/// More of the threads: those of a chain's nodes are often not the busiest.
const TOP_THREADS: usize = 15;

pub fn build(
    meta: &RecordMeta,
    lines: &[WindowLine],
    chains: &[ChainSpec],
    t: &Tables,
    rows: &[Row],
    view: &View,
) -> Value {
    let calls: Vec<&Row> = rows
        .iter()
        .filter(|r| r.table == CALLBACK && view.row(t, r.id))
        .collect();
    let time = seconds(meta).filter(|s| *s > 0.0);
    let slowest: Vec<Value> = calls
        .iter()
        .take(TOP)
        .map(|r| {
            let mut v = quantiles(Some(r));
            let total: u64 = t.lat[CALLBACK][r.id].iter().map(|(ns, _)| ns).sum();
            v["name"] = json!(t.names.get(r.id));
            v["hz"] = json!(time.map(|s| tenth(r.n as f64 / s)));
            v["busy_pct"] = json!(time.map(|s| tenth(total as f64 / 1e7 / s)));
            v["entity"] = json!(r.id);
            v
        })
        .collect();
    json!({
        "how_to_read": "orma guide",
        "chains": chains.iter().map(|c| chain(c, t, rows)).collect::<Vec<_>>(),
        "callbacks": {"total": calls.len(), "slowest_by_p99": slowest},
        "subscription_loss": loss(t, view),
        "cpu": cpu(meta, lines, t),
        "measurement": measurement(meta, chains, t, view),
    })
}

fn quantiles(r: Option<&Row>) -> Value {
    let q = |i: usize| r.map(|r| r.q[i]);
    json!({
        "n": r.map_or(0, |r| r.n), "p50_ns": q(0), "p90_ns": q(1), "p99_ns": q(2), "max_ns": q(4),
    })
}

/// Every step of the chain, one no publish reached too. The times are to the first publish made
/// from each source publish; `outputs` counts all of them.
fn chain(c: &ChainSpec, t: &Tables, rows: &[Row]) -> Value {
    let row = |table: &str, id: &str| rows.iter().find(|r| r.table == table && r.id == id);
    let mut steps = Vec::new();
    for (k, asked) in c.topics.iter().enumerate().skip(1) {
        let before = steps.len();
        for (id, (name, step, topic)) in &t.steps {
            if *name != c.name || *step != k {
                continue;
            }
            let all = row(CHAIN, id);
            let mut v = quantiles(row(CHAIN_FIRST, id).or(all));
            v["step"] = json!(k);
            v["topic"] = json!(topic_name(topic));
            v["outputs"] = json!(all.map(|r| r.n));
            steps.push(v);
        }
        if steps.len() == before {
            let mut v = quantiles(None);
            v["step"] = json!(k);
            v["topic"] = json!(topic_name(asked));
            v["outputs"] = json!(0);
            steps.push(v);
        }
    }
    let counts = t.chains.get(&c.name);
    json!({
        "name": c.name,
        "mode": match c.mode {
            ChainMode::Lineage => "lineage",
            ChainMode::First => "first",
        },
        "source": topic_name(&c.topics[0]),
        "published": t.sources.get(&c.name).copied().unwrap_or(0),
        "complete": counts.map(|c| c.0),
        "broken": counts.map(|c| c.1),
        "steps": steps,
    })
}

fn loss(t: &Tables, view: &View) -> Value {
    let subs: Vec<_> = t
        .sub_takes
        .iter()
        .filter(|(id, _)| view.row(t, id))
        .collect();
    let mut lossy: Vec<_> = subs
        .iter()
        .filter_map(|(id, e)| Some((e.lost.filter(|l| *l > 0)?, *id, *e)))
        .collect();
    lossy.sort_by_key(|(lost, ..)| std::cmp::Reverse(*lost));
    let most: Vec<Value> = lossy
        .iter()
        .take(TOP)
        .map(|(lost, id, e)| {
            json!({
                "topic": topic_name(&e.topic), "node": t.node(id), "entity": id,
                "taken": (e.measured > 0).then_some(e.taken), "lost": lost,
                "windows_measured": e.lost_measured, "windows": e.present,
            })
        })
        .collect();
    json!({
        "subscriptions": subs.len(),
        "measured": subs.iter().filter(|(_, e)| e.lost.is_some()).count(),
        "lost": subs.iter().filter_map(|(_, e)| e.lost).reduce(|a, b| a + b),
        "with_loss": lossy.len(),
        "most_lost": most,
    })
}

fn seconds(meta: &RecordMeta) -> Option<f64> {
    let ns = meta
        .ended
        .as_ref()?
        .mono_ns
        .checked_sub(meta.started.mono_ns)?;
    Some(ns as f64 / 1e9)
}

fn tenth(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// The mean of the values, `None` without any.
fn mean(v: &[f64]) -> Option<f64> {
    (!v.is_empty()).then(|| tenth(v.iter().sum::<f64>() / v.len() as f64))
}

/// The largest means first.
fn top<K: Ord>(all: BTreeMap<K, Vec<f64>>) -> Vec<(K, f64)> {
    let mut v: Vec<(K, f64)> = all
        .into_iter()
        .filter_map(|(k, v)| Some((k, mean(&v)?)))
        .collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1));
    v.truncate(TOP);
    v
}

/// A thread over the windows.
#[derive(Default)]
struct Seen<'a> {
    pid: u32,
    name: &'a str,
    bucket: &'a str,
    schedule: String,
    pct: Vec<f64>,
    cpus: BTreeSet<u32>,
}

/// Where the CPU time went, in % of one CPU: means over the windows with a value, and per thread the
/// kernel's own run time and time spent ready but not run, over the whole recording.
fn cpu(meta: &RecordMeta, lines: &[WindowLine], t: &Tables) -> Value {
    let mut host = Vec::new();
    let mut cpus: BTreeMap<usize, Vec<f64>> = BTreeMap::new();
    let mut processes: BTreeMap<(u32, &str), Vec<f64>> = BTreeMap::new();
    let mut threads: BTreeMap<u32, Seen> = BTreeMap::new();
    let mut executors: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for w in lines.iter().map(|l| &l.snap) {
        if let Some(u) = w.host.as_ref().and_then(|h| h.usage.as_ref()) {
            host.extend(u.cpu_pct);
            for (i, busy) in u.cpus.iter().enumerate() {
                cpus.entry(i).or_default().extend(*busy);
            }
        }
        let named = w.other_processes.iter().flat_map(|o| &o.named);
        let named = named.map(|p| (p.pid, &p.comm, p.cpu_pct));
        for (pid, comm, pct) in w
            .processes
            .iter()
            .map(|p| (p.pid, &p.comm, p.cpu_pct))
            .chain(named)
        {
            processes.entry((pid, comm)).or_default().extend(pct);
        }
        for e in &w.executors {
            let nodes = e.nodes.iter().filter_map(|n| t.node(n));
            executors.entry(&e.id).or_default().extend(nodes);
        }
        for th in w.threads.iter().filter(|th| th.policy != "unknown") {
            let s = threads.entry(th.tid).or_default();
            s.pid = th
                .id
                .split(':')
                .nth(1)
                .and_then(|p| p.parse().ok())
                .unwrap_or(0);
            s.name = &th.name;
            s.bucket = &th.bucket;
            s.schedule = format!("{} {}", th.policy, th.prio);
            s.pct.extend(th.cpu_pct);
            s.cpus.extend(&th.cpus);
        }
    }
    // Every node whose callbacks the thread runs: with several they wait for each other.
    let nodes = |bucket: &str| -> Vec<String> {
        match bucket.split_once(':') {
            Some(("node", id)) => t.node(id).into_iter().map(Into::into).collect(),
            Some(("executor", id)) => {
                let on = executors.get(id).into_iter().flatten();
                on.map(|n| (*n).to_string()).collect()
            }
            _ => Vec::new(),
        }
    };
    let time = seconds(meta).filter(|s| *s > 0.0);
    let pct = |ns: u64| time.map(|s| tenth(ns as f64 / 1e7 / s));
    // Callbacks inside callbacks count twice, which no executor makes.
    let mut in_callbacks: BTreeMap<u32, u64> = BTreeMap::new();
    for (ns, at) in t
        .lat
        .get(CALLBACK)
        .into_iter()
        .flat_map(|l| l.values().flatten())
    {
        if let Some((_, Some(tid))) = at {
            *in_callbacks.entry(*tid).or_default() += ns;
        }
    }
    // The kernel's counters where the thread lived to the end, else the windows' CPU alone.
    let counted = meta.interference.iter().flat_map(|i| &i.threads);
    // By tid: the pid, the name, and the shares run and waited.
    type Load<'a> = (u32, &'a str, Option<f64>, Option<f64>);
    let mut all: BTreeMap<u32, Load> = threads
        .iter()
        .map(|(tid, s)| (*tid, (s.pid, s.name, mean(&s.pct), None)))
        .collect();
    all.extend(counted.map(|c| (c.tid, (c.pid, &*c.comm, pct(c.run_ns), pct(c.wait_ns)))));
    let mut all: Vec<_> = all.into_iter().collect();
    let load = |r: Option<f64>, w: Option<f64>| r.unwrap_or(0.0) + w.unwrap_or(0.0);
    all.sort_by(|(_, a), (_, b)| load(b.2, b.3).total_cmp(&load(a.2, a.3)));
    let none = Seen::default();
    let busiest: Vec<Value> = all
        .iter()
        .take(TOP_THREADS)
        .map(|(tid, (pid, name, run, wait))| {
            let seen = threads.get(tid).unwrap_or(&none);
            json!({
                "pid": pid, "tid": tid, "name": name, "nodes": nodes(seen.bucket),
                "schedule": (!seen.schedule.is_empty()).then_some(&seen.schedule),
                "cpus": seen.cpus, "run_pct": run, "wait_pct": wait,
                "callback_pct": in_callbacks.get(tid).and_then(|ns| pct(*ns)),
            })
        })
        .collect();
    let over = |v: &&Vec<f64>| mean(v).is_some_and(|p| p > 90.0);
    let full = cpus.values().filter(over).count();
    let online = cpus.values().filter(|v| !v.is_empty()).count();
    json!({
        // Older recordings hold the CPUs orma-collectd might use there.
        "cpus": if online > 0 { online } else { meta.host.cpus as usize },
        "cpus_over_90_pct": full,
        "host_pct": mean(&host),
        "busiest_cpus": top(cpus).into_iter()
            .map(|(cpu, pct)| json!({"cpu": cpu, "busy_pct": pct})).collect::<Vec<_>>(),
        "busiest_processes": top(processes).into_iter()
            .map(|((pid, name), pct)| json!({"pid": pid, "name": name, "cpu_pct": pct}))
            .collect::<Vec<_>>(),
        "busiest_threads": busiest,
    })
}

fn measurement(meta: &RecordMeta, chains: &[ChainSpec], t: &Tables, view: &View) -> Value {
    let d = &meta.drops;
    json!({
        "state": meta.state,
        "duration_s": seconds(meta).map(tenth),
        "events": meta.counts.values().map(|c| c.events).sum::<u64>(),
        "events_lost": {
            "total": meta.counts.values().map(|c| c.lost).sum::<u64>(),
            "shm_ring": d.shm_ring, "ormad_ring": d.ormad_ring, "lttng": d.lttng,
        },
        "takes_not_paired": t.topic_ambiguous.values().copied().reduce(|a, b| a + b),
        "options_off": options_off(&meta.options),
        "not_measured": not_measured(meta, chains, t, view),
    })
}

/// The options of `orma record` that add values and were not on.
fn options_off(o: &RecordOptions) -> Vec<&'static str> {
    [
        ("sched", o.sched),
        ("rmw", o.rmw),
        ("loss", o.loss),
        ("dds", o.dds),
        ("futex", o.futex),
        ("gpu", o.gpu),
    ]
    .into_iter()
    .filter(|(_, on)| *on != Some(true))
    .map(|(name, _)| name)
    .collect()
}

fn not_measured(meta: &RecordMeta, chains: &[ChainSpec], t: &Tables, view: &View) -> Vec<Value> {
    let mut out = Vec::new();
    if chains.is_empty() {
        out.push(json!({
            "item": "chains", "reason": "the recording has no chain and none was given with --chain; `orma path \
                       --record DIR` finds them",
        }));
    }
    if !t.lat.contains_key(CALLBACK) {
        out.push(json!({
            "item": "callbacks", "reason": "the recording has no callback events",
        }));
    }
    let unknown: Vec<_> = t
        .sub_takes
        .iter()
        .filter(|(id, e)| e.lost.is_none() && view.row(t, id))
        .collect();
    if !unknown.is_empty() {
        let topics: BTreeSet<&str> = unknown.iter().map(|(_, e)| topic_name(&e.topic)).collect();
        out.push(json!({
            "item": "subscription loss", "n": unknown.len(),
            "topics": topics.into_iter().take(TOP).collect::<Vec<_>>(),
            "reason": "no window has a loss count: no publisher orma saw was connected, or the \
                       takes were not measured",
        }));
    }
    if meta
        .interference
        .as_ref()
        .is_none_or(|i| i.threads.is_empty())
    {
        out.push(json!({
            "item": "threads' wait_pct",
            "reason": "no recorded process was there when the recording ended",
        }));
    }
    // By collection point: one missing in many processes, or for many topics, is one entry.
    let mut points: BTreeMap<&str, (u64, BTreeSet<u32>, &str)> = BTreeMap::new();
    for m in &meta.probes_missing {
        let e = points
            .entry(&m.point)
            .or_insert_with(|| (0, BTreeSet::new(), &m.reason));
        e.0 += 1;
        e.1.extend(m.pid);
    }
    for (point, (n, pids, reason)) in points {
        out.push(json!({"item": point, "n": n, "processes": pids.len(), "reason": reason}));
    }
    let mut gaps: BTreeMap<&str, (u64, u64, &str)> = BTreeMap::new();
    for g in &meta.gaps {
        let e = gaps.entry(&g.source).or_insert((0, 0, &g.reason));
        e.0 += 1;
        e.1 += g.to_ns.saturating_sub(g.from_ns);
    }
    for (source, (n, ns, reason)) in gaps {
        out.push(json!({"item": format!("{source} gap"), "n": n, "gap_ns": ns, "reason": reason}));
    }
    if meta.state != RecordState::Finalized {
        out.push(json!({
            "item": "events_lost",
            "reason": "the recording was not finalized: losses after its last meta.json are not in \
                       the counts",
        }));
    }
    out
}

fn pct(v: &Value) -> String {
    v.as_f64().map_or_else(|| "-".into(), |p| format!("{p:.1}"))
}

/// A JSON number, or `-` for null.
fn num(v: &Value) -> String {
    v.as_u64().map_or_else(|| "-".into(), |n| n.to_string())
}

fn time(v: &Value) -> String {
    v.as_u64().map_or_else(|| "-".into(), us)
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn render_cpu(s: &mut String, c: &Value) {
    let busy: Vec<String> = list(&c["busiest_cpus"])
        .iter()
        .map(|r| format!("cpu{} {}", num(&r["cpu"]), pct(&r["busy_pct"])))
        .collect();
    let _ = writeln!(
        s,
        "\nCPU, % of one: host {} of {} CPUs, {} over 90 %; busiest {}",
        pct(&c["host_pct"]),
        num(&c["cpus"]),
        num(&c["cpus_over_90_pct"]),
        if busy.is_empty() {
            "-".into()
        } else {
            busy.join(", ")
        },
    );
    for r in list(&c["busiest_processes"]) {
        let _ = writeln!(
            s,
            "{:>8}  {} (pid {})",
            pct(&r["cpu_pct"]),
            r["name"].as_str().unwrap_or_default(),
            num(&r["pid"])
        );
    }
    let threads = list(&c["busiest_threads"]);
    if !threads.is_empty() {
        let _ = writeln!(
            s,
            "{:>8} {:>8} {:>8}  thread (wait: ready, but not run; in cb: wall time in callbacks)",
            "run", "wait", "in cb"
        );
    }
    for r in threads {
        let nodes: Vec<&str> = list(&r["nodes"]).iter().filter_map(Value::as_str).collect();
        let cpus: Vec<String> = list(&r["cpus"]).iter().map(num).collect();
        let _ = writeln!(
            s,
            "{:>8} {:>8} {:>8}  {} tid {} {}, {}, seen on cpus {}",
            pct(&r["run_pct"]),
            pct(&r["wait_pct"]),
            pct(&r["callback_pct"]),
            r["name"].as_str().unwrap_or_default(),
            num(&r["tid"]),
            if nodes.is_empty() {
                "no node known".into()
            } else {
                nodes.join(" ")
            },
            r["schedule"].as_str().unwrap_or("-"),
            cpus.join(","),
        );
    }
}

/// The values of `build` as short tables.
pub fn render(v: &Value) -> String {
    let mut s = String::new();
    let times = |r: &Value| {
        let [p50, p90, p99, max] = ["p50_ns", "p90_ns", "p99_ns", "max_ns"].map(|k| time(&r[k]));
        format!("{p50:>10} {p90:>10} {p99:>10} {max:>10}")
    };
    let head = format!("{:>10} {:>10} {:>10} {:>10}", "p50", "p90", "p99", "max");
    for c in list(&v["chains"]) {
        let _ = writeln!(
            s,
            "\nchain {} ({}) from {}: {} published, {} complete, {} broken; source publish -> first \
             output [us]\n\
             {:>8} {:>8} {head}  step",
            c["name"].as_str().unwrap_or_default(),
            c["mode"].as_str().unwrap_or_default(),
            c["source"].as_str().unwrap_or_default(),
            num(&c["published"]),
            num(&c["complete"]),
            num(&c["broken"]),
            "n",
            "outputs",
        );
        for r in list(&c["steps"]) {
            let _ = writeln!(
                s,
                "{:>8} {:>8} {}  {} {}",
                num(&r["n"]),
                num(&r["outputs"]),
                times(r),
                num(&r["step"]),
                r["topic"].as_str().unwrap_or_default()
            );
        }
    }
    let slowest = list(&v["callbacks"]["slowest_by_p99"]);
    let _ = writeln!(
        s,
        "\ncallback duration (wall time), {} of {} by p99 [us]\n{:>8} {:>8} {:>8} {head}  callback",
        slowest.len(),
        num(&v["callbacks"]["total"]),
        "n",
        "Hz",
        "busy %",
    );
    for r in slowest {
        let name = r["name"].as_str().or(r["entity"].as_str());
        let _ = writeln!(
            s,
            "{:>8} {:>8} {:>8} {}  {}",
            num(&r["n"]),
            pct(&r["hz"]),
            pct(&r["busy_pct"]),
            times(r),
            name.unwrap_or_default()
        );
    }
    let l = &v["subscription_loss"];
    let _ = writeln!(
        s,
        "\nsubscription loss: {} lost, in {} of {} measured subscriptions ({} in all)",
        num(&l["lost"]),
        num(&l["with_loss"]),
        num(&l["measured"]),
        num(&l["subscriptions"]),
    );
    let most = list(&l["most_lost"]);
    if !most.is_empty() {
        let _ = writeln!(
            s,
            "{:>10} {:>10} {:>9}  subscription",
            "taken", "lost", "windows"
        );
    }
    for r in most {
        let windows = format!("{}/{}", num(&r["windows_measured"]), num(&r["windows"]));
        let _ = writeln!(
            s,
            "{:>10} {:>10} {windows:>9}  {} sub {}",
            num(&r["taken"]),
            num(&r["lost"]),
            r["node"].as_str().unwrap_or("-"),
            r["topic"].as_str().unwrap_or_default()
        );
    }
    render_cpu(&mut s, &v["cpu"]);
    let m = &v["measurement"];
    let off: Vec<&str> = list(&m["options_off"])
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let _ = writeln!(
        s,
        "\nmeasurement: {}, {} s, {} events, {} lost, {} takes not paired; options off: {}",
        m["state"].as_str().unwrap_or_default(),
        pct(&m["duration_s"]),
        num(&m["events"]),
        num(&m["events_lost"]["total"]),
        num(&m["takes_not_paired"]),
        if off.is_empty() {
            "-".into()
        } else {
            off.join(" ")
        },
    );
    for r in list(&m["not_measured"]) {
        let count = r["n"]
            .as_u64()
            .map_or_else(String::new, |n| format!(" ({n})"));
        let _ = writeln!(
            s,
            "not measured: {}{count}: {}",
            r["item"].as_str().unwrap_or_default(),
            r["reason"].as_str().unwrap_or_default()
        );
    }
    s.push_str("how to read this: orma guide\n");
    s
}
