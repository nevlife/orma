//! `--summary`: the chains, the slowest callbacks, the losses and what the numbers rest on, in a
//! few KB. `null` is not measured, 0 a measured zero. It states values and no cause.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use orma_proto::msg::{ChainMode, ChainSpec, RecordMeta, RecordOptions, RecordState};
use serde_json::{Value, json};

use super::{CALLBACK, CHAIN, CHAIN_FIRST, Row, Tables, View, topic_name, us};

/// Rows of the callbacks, of the subscriptions with loss, and topics named in one entry.
const TOP: usize = 5;

pub fn build(
    meta: &RecordMeta,
    chains: &[ChainSpec],
    t: &Tables,
    rows: &[Row],
    view: &View,
) -> Value {
    let calls: Vec<&Row> = rows
        .iter()
        .filter(|r| r.table == CALLBACK && view.row(t, r.id))
        .collect();
    let slowest: Vec<Value> = calls
        .iter()
        .take(TOP)
        .map(|r| {
            let mut v = quantiles(Some(r));
            v["name"] = json!(t.names.get(r.id));
            v["entity"] = json!(r.id);
            v
        })
        .collect();
    json!({
        "chains": chains.iter().map(|c| chain(c, t, rows)).collect::<Vec<_>>(),
        "callbacks": {"total": calls.len(), "slowest_by_p99": slowest},
        "subscription_loss": loss(t, view),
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

fn measurement(meta: &RecordMeta, chains: &[ChainSpec], t: &Tables, view: &View) -> Value {
    let d = &meta.drops;
    json!({
        "state": meta.state,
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
            "item": "chains", "reason": "the recording has no chain and none was given with --chain",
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
            "\nchain {} ({}) from {}: {} complete, {} broken; source publish -> first output [us]\n\
             {:>8} {:>8} {head}  step",
            c["name"].as_str().unwrap_or_default(),
            c["mode"].as_str().unwrap_or_default(),
            c["source"].as_str().unwrap_or_default(),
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
        "\ncallback duration, {} of {} by p99 [us]\n{:>8} {head}  callback",
        slowest.len(),
        num(&v["callbacks"]["total"]),
        "n",
    );
    for r in slowest {
        let name = r["name"].as_str().or(r["entity"].as_str());
        let _ = writeln!(
            s,
            "{:>8} {}  {}",
            num(&r["n"]),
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
    let m = &v["measurement"];
    let off: Vec<&str> = list(&m["options_off"])
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let _ = writeln!(
        s,
        "\nmeasurement: {}, {} events, {} lost, {} takes not paired; options off: {}",
        m["state"].as_str().unwrap_or_default(),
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
    s
}
