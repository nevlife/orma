//! CSV export of a recording's windows. One row per window, entity and
//! field: `t_mono_ns,t_real_ns,metric,id,field,value`, with the field names of the window message
//! (`duration.p99_ns` for a latency bundle) and an empty value for `null`. The meta goes next
//! to the CSV as the sidecar. A list of values or entries is `<field>.<k>`, by its `path` or
//! `publisher` where an entry has one; lists of ids are left out. A chain's id is its name.
//! `host` has a row per CPU, zone, counter, interface, GPU, disk, engine and power rail
//! (`cpu:<n>`, `thermal:<name>`, `throttle:<name>`, `net:<name>`, `udp`, `gpu:<index>`,
//! `disk:<name>`, `engine:<name>`, `power:<source>:<rail>`, `power:<source>` for a missing one),
//! and for the CPU total, memory bus, memory and `/dev/shm` (`usage`, `memory_bus`, `memory`,
//! `shm`, `shm:<group>`). `other_processes` has a row per named process (its pid), `rest` and
//! `unattributed`; `hists` a row per entity with its latency histograms' non-zero buckets.

use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::Path;

use serde_json::Value;

use super::{META, WINDOWS};

pub const METRICS: &[&str] = &[
    "processes",
    "threads",
    "nodes",
    "executors",
    "callbacks",
    "topics",
    "subscriptions",
    "flows",
    "spans",
    "chains",
    "host",
    "agent",
    "other_processes",
    "hists",
];

fn cell(text: &str) -> String {
    if text.contains([',', '"', '\n']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_string()
    }
}

fn join(prefix: &str, k: &str) -> String {
    if prefix.is_empty() {
        k.to_string()
    } else {
        format!("{prefix}.{k}")
    }
}

/// Scalar leaves of `value` under `prefix`. A list of strings is a list of ids and is left out.
fn leaves(prefix: &str, value: &Value, out: &mut Vec<(String, String)>) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                leaves(&join(prefix, k), v, out);
            }
        }
        Value::Array(list) if list.iter().any(Value::is_string) => {}
        Value::Array(list) => {
            for (k, v) in list.iter().enumerate() {
                let key = ["path", "publisher"]
                    .iter()
                    .find_map(|f| v[*f].as_str())
                    .map_or_else(|| k.to_string(), str::to_string);
                leaves(&join(prefix, &key), v, out);
            }
        }
        Value::Null => out.push((prefix.into(), String::new())),
        Value::String(s) => out.push((prefix.into(), s.clone())),
        v => out.push((prefix.into(), v.to_string())),
    }
}

/// The host's rows: id, then its scalar leaves.
fn host_rows(host: &Value) -> Vec<(String, Vec<(String, String)>)> {
    // The field the id already carries is left out.
    let row = |id: String, v: &Value, in_id: &str| {
        let mut fields = Vec::new();
        leaves("", v, &mut fields);
        fields.retain(|(f, _)| f != in_id);
        (id, fields)
    };
    let list = |key: &str| host[key].as_array().cloned().unwrap_or_default();
    let mut rows = Vec::new();
    let usage = &host["usage"];
    let busy = usage["cpus"].as_array().cloned().unwrap_or_default();
    for (n, mhz) in list("cpu_mhz").iter().enumerate() {
        let mut cpu = serde_json::json!({ "mhz": mhz });
        if let Some(b) = busy.get(n) {
            cpu["busy_pct"] = b.clone();
        }
        rows.push(row(format!("cpu:{n}"), &cpu, ""));
    }
    if usage.is_object() {
        let total = serde_json::json!({ "cpu_pct": usage["cpu_pct"] });
        rows.push(row("usage".into(), &total, ""));
    }
    for d in usage["disks"].as_array().into_iter().flatten() {
        let id = format!("disk:{}", d["name"].as_str().unwrap_or(""));
        rows.push(row(id, d, "name"));
    }
    for e in &list("engines") {
        let id = format!("engine:{}", e["name"].as_str().unwrap_or(""));
        rows.push(row(id, e, "name"));
    }
    if host["memory_bus"].is_object() {
        rows.push(row("memory_bus".into(), &host["memory_bus"], ""));
    }
    let power = &host["power"];
    for r in power["rails"].as_array().into_iter().flatten() {
        let (source, name) = (
            r["source"].as_str().unwrap_or(""),
            r["name"].as_str().unwrap_or(""),
        );
        let watts = serde_json::json!({ "watts": r["watts"] });
        rows.push(row(format!("power:{source}:{name}"), &watts, ""));
    }
    for m in power["missing"].as_array().into_iter().flatten() {
        let source = m["source"].as_str().unwrap_or("");
        let reason = serde_json::json!({ "missing": m["reason"] });
        rows.push(row(format!("power:{source}"), &reason, ""));
    }
    for t in &list("thermal") {
        rows.push(row(
            format!("thermal:{}", t["name"].as_str().unwrap_or("")),
            t,
            "name",
        ));
    }
    for (name, count) in host["throttle"].as_object().into_iter().flatten() {
        let counter = serde_json::json!({ "count": count });
        rows.push(row(format!("throttle:{name}"), &counter, ""));
    }
    for i in &list("net") {
        rows.push(row(
            format!("net:{}", i["name"].as_str().unwrap_or("")),
            i,
            "name",
        ));
    }
    if host["udp"].is_object() {
        rows.push(row("udp".into(), &host["udp"], ""));
    }
    for g in &list("gpus") {
        let (id, mut fields) = row(format!("gpu:{}", g["index"]), g, "index");
        let throttle: Vec<&str> = g["throttle"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        fields.push(("throttle".into(), throttle.join("|")));
        rows.push((id, fields));
    }
    if usage["memory"].is_object() {
        rows.push(row("memory".into(), &usage["memory"], ""));
    }
    if usage["dev_shm"].is_object() {
        rows.push(row("shm".into(), &usage["dev_shm"], ""));
    }
    for g in usage["dev_shm"]["groups"].as_array().into_iter().flatten() {
        rows.push(row(
            format!("shm:{}", g["name"].as_str().unwrap_or("")),
            g,
            "name",
        ));
    }
    rows
}

/// A window entity's id and scalar leaves; a chain's steps are by index.
fn entity_row(metric: &str, entity: &Value) -> (String, Vec<(String, String)>) {
    let id = entity["id"]
        .as_str()
        .or_else(|| entity["name"].as_str().filter(|_| metric == "chains"))
        .unwrap_or(metric)
        .to_string();
    let mut fields = Vec::new();
    leaves("", entity, &mut fields);
    fields.retain(|(f, _)| f != "id");
    (id, fields)
}

/// The named processes by pid, then the rest and what no process holds.
fn other_rows(o: &Value) -> Vec<(String, Vec<(String, String)>)> {
    let mut rows: Vec<_> = o["named"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| {
            let mut fields = Vec::new();
            leaves("", p, &mut fields);
            fields.retain(|(f, _)| f != "pid");
            (p["pid"].to_string(), fields)
        })
        .collect();
    let rest = serde_json::json!({
        "count": o["rest_count"], "cpu_pct": o["rest_cpu_pct"], "rss_bytes": o["rest_rss_bytes"]
    });
    let unattributed = serde_json::json!({ "cpu_pct": o["unattributed_cpu_pct"] });
    for (id, v) in [("rest", rest), ("unattributed", unattributed)] {
        let mut fields = Vec::new();
        leaves("", &v, &mut fields);
        rows.push((id.into(), fields));
    }
    rows
}

/// Each entity's histograms: the scheme, then the count of each non-zero bucket by its index.
fn hist_rows(hists: &Value) -> Vec<(String, Vec<(String, String)>)> {
    let mut rows = Vec::new();
    for (id, fields) in hists.as_object().into_iter().flatten() {
        let mut out = Vec::new();
        for (field, h) in fields.as_object().into_iter().flatten() {
            out.push((
                format!("{field}.scheme"),
                h["scheme"].as_str().unwrap_or("").into(),
            ));
            for (i, c) in h["counts"].as_array().into_iter().flatten().enumerate() {
                if c.as_u64() != Some(0) {
                    out.push((format!("{field}.{i}"), c.to_string()));
                }
            }
        }
        rows.push((id.clone(), out));
    }
    rows
}

/// Writes the CSV of `metrics` (all when empty) and returns the rows written.
pub fn export(dir: &Path, out: &Path, metrics: &[String]) -> Result<u64, String> {
    if let Some(bad) = metrics.iter().find(|m| !METRICS.contains(&m.as_str())) {
        return Err(format!("unknown metric {bad:?}, not one of {METRICS:?}"));
    }
    let chosen: Vec<&str> = if metrics.is_empty() {
        METRICS.to_vec()
    } else {
        metrics.iter().map(String::as_str).collect()
    };
    let io_err = |p: &Path, e: io::Error| format!("{}: {e}", p.display());
    let windows = dir.join(WINDOWS);
    let input = BufReader::new(File::open(&windows).map_err(|e| io_err(&windows, e))?);
    let mut csv = BufWriter::new(File::create(out).map_err(|e| io_err(out, e))?);
    let mut rows = 0;
    let mut write = |line: String| csv.write_all(line.as_bytes()).map_err(|e| io_err(out, e));
    write("t_mono_ns,t_real_ns,metric,id,field,value\n".into())?;
    for line in input.lines() {
        let line = line.map_err(|e| io_err(&windows, e))?;
        let v: Value =
            serde_json::from_str(&line).map_err(|e| format!("{}: {e}", windows.display()))?;
        let (t_mono, t_real) = (&v["t_mono_ns"], &v["t_real_ns"]);
        for metric in &chosen {
            let snap = &v["snap"][*metric];
            let entities = match (snap, *metric) {
                (Value::Null, _) => Vec::new(),
                (host, "host") => host_rows(host),
                (o, "other_processes") => other_rows(o),
                (h, "hists") => hist_rows(h),
                (Value::Array(list), _) => list.iter().map(|e| entity_row(metric, e)).collect(),
                (one, _) => vec![entity_row(metric, one)],
            };
            for (id, fields) in entities {
                for (field, value) in &fields {
                    write(format!(
                        "{t_mono},{t_real},{metric},{},{},{}\n",
                        cell(&id),
                        cell(field),
                        cell(value)
                    ))?;
                    rows += 1;
                }
            }
        }
    }
    csv.flush().map_err(|e| io_err(out, e))?;
    let sidecar = out.with_extension("meta.json");
    std::fs::copy(dir.join(META), &sidecar).map_err(|e| io_err(&sidecar, e))?;
    Ok(rows)
}
