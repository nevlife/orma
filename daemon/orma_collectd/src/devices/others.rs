//! The processes orma does not observe (design 20.17.1): each one's `/proc/<pid>/stat`, which any
//! user may read, gives its CPU time and memory.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use orma_proto::msg::{HostProcess, OtherProcesses, Window};

use crate::model::procfs::parse_stat;
use crate::sys;

/// The processes named one by one: this many with the most CPU and as many with the most memory.
const NAMED: usize = 8;

struct Seen {
    starttime: u64,
    comm: String,
    ticks: u64,
    rss_bytes: u64,
}

/// Per pid, its `starttime` and CPU ticks.
type Ticks = BTreeMap<u32, (u64, u64)>;

#[derive(Default)]
pub struct Others {
    prev: Option<(u64, Ticks)>,
}

fn processes(root: &Path) -> BTreeMap<u32, Seen> {
    let page = sys::page_size();
    let mut text = String::new();
    let mut seen = BTreeMap::new();
    for e in fs::read_dir(root.join("proc")).into_iter().flatten() {
        let Some(pid) = e.ok().and_then(|e| e.file_name().to_str()?.parse().ok()) else {
            continue;
        };
        text.clear();
        let path = root.join(format!("proc/{pid}/stat"));
        if File::open(path)
            .and_then(|mut f| f.read_to_string(&mut text))
            .is_err()
        {
            continue;
        }
        if let Some(s) = parse_stat(&text) {
            let row = Seen {
                starttime: s.starttime(),
                ticks: s.cpu_ticks(),
                rss_bytes: s.rss_pages() * page,
                comm: s.comm,
            };
            seen.insert(pid, row);
        }
    }
    seen
}

fn hundredths(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

impl Others {
    pub fn start(&mut self, root: &Path, at_ns: u64) {
        self.prev.get_or_insert_with(|| {
            let ticks = processes(root).into_iter();
            (
                at_ns,
                ticks.map(|(p, s)| (p, (s.starttime, s.ticks))).collect(),
            )
        });
    }

    pub fn stop(&mut self) {
        self.prev = None;
    }

    /// The processes not in `w`, since the last sample. CPU is in % of one CPU, null without an
    /// earlier sample.
    pub fn sample(&mut self, root: &Path, at_ns: u64, w: &Window) -> OtherProcesses {
        let observed: Vec<_> = w.processes.iter().map(|p| (p.pid, p.cpu_pct)).collect();
        let host = w.host.as_ref().and_then(|h| h.usage.as_ref()?.cpu_pct);
        self.others(root, at_ns, host, &observed)
    }

    /// `observed`: the pid and CPU of each process orma observes; `host`: the host's CPU.
    fn others(
        &mut self,
        root: &Path,
        at_ns: u64,
        host: Option<f64>,
        observed: &[(u32, Option<f64>)],
    ) -> OtherProcesses {
        let pids: BTreeSet<u32> = observed.iter().map(|o| o.0).collect();
        let seen = processes(root);
        let tick_ns = 1e9 / sys::clock_ticks() as f64;
        let cpu = |pid: u32, s: &Seen| {
            let (prev_at, prev) = self.prev.as_ref()?;
            // A process not there before began since, so all its time is of this window.
            let before = prev.get(&pid).filter(|(start, _)| *start == s.starttime);
            let ticks = s.ticks.saturating_sub(before.map_or(0, |(_, t)| *t));
            let window = at_ns.saturating_sub(*prev_at).max(1) as f64;
            Some(hundredths(ticks as f64 * tick_ns * 100.0 / window))
        };
        let mut rows: Vec<HostProcess> = seen
            .iter()
            .filter(|(pid, _)| !pids.contains(pid))
            .map(|(pid, s)| HostProcess {
                pid: *pid,
                comm: s.comm.clone(),
                cpu_pct: cpu(*pid, s),
                rss_bytes: s.rss_bytes,
            })
            .collect();
        let ticks = seen.iter().map(|(p, s)| (*p, (s.starttime, s.ticks)));
        self.prev = Some((at_ns, ticks.collect()));

        rows.sort_by(|a, b| {
            b.cpu_pct
                .unwrap_or(0.0)
                .total_cmp(&a.cpu_pct.unwrap_or(0.0))
        });
        let busy = rows
            .iter()
            .take(NAMED)
            .filter(|p| p.cpu_pct > Some(0.0))
            .count();
        rows[busy..].sort_by_key(|p| std::cmp::Reverse(p.rss_bytes));
        let rest = rows.split_off((busy + NAMED).min(rows.len()));
        // A process orma observes without a CPU value leaves the remainder unknown, not larger.
        let observed_cpu: Option<f64> = observed.iter().map(|o| o.1).sum();
        let named_cpu: Option<f64> = rows.iter().chain(&rest).map(|p| p.cpu_pct).sum();
        OtherProcesses {
            unattributed_cpu_pct: host
                .zip(observed_cpu)
                .zip(named_cpu)
                .map(|((h, o), n)| hundredths(h - o - n)),
            rest_count: rest.len() as u64,
            rest_cpu_pct: rest
                .iter()
                .map(|p| p.cpu_pct)
                .sum::<Option<f64>>()
                .map(hundredths),
            rest_rss_bytes: rest.iter().map(|p| p.rss_bytes).sum(),
            named: rows,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tree(std::path::PathBuf);

    impl Tree {
        fn new() -> Tree {
            let dir = std::env::temp_dir().join(format!("orma_others_{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            Tree(dir)
        }
        /// A process with `ticks` of CPU and `pages` resident, started at `start`.
        fn proc(&self, pid: u32, comm: &str, start: u64, ticks: u64, pages: u64) {
            let dir = self.0.join(format!("proc/{pid}"));
            fs::create_dir_all(&dir).unwrap();
            let mut f: Vec<String> = (3..=52).map(|_| "0".to_string()).collect();
            f[14 - 3] = ticks.to_string();
            f[22 - 3] = start.to_string();
            f[24 - 3] = pages.to_string();
            let text = format!("{pid} ({comm}) S {}\n", f[1..].join(" "));
            fs::write(dir.join("stat"), text).unwrap();
        }
        fn gone(&self, pid: u32) {
            let _ = fs::remove_dir_all(self.0.join(format!("proc/{pid}")));
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_processes_orma_does_not_observe_add_up_to_the_host() {
        let tick_ns = 1e9 / sys::clock_ticks() as f64;
        let s = 1_000_000_000u64;
        let t = Tree::new();
        t.proc(1, "seen", 5, 0, 1);
        for pid in 10..30u32 {
            t.proc(pid, &format!("p{pid}"), 7, 0, u64::from(pid));
        }
        t.proc(40, "gone", 7, 0, 1);
        let mut o = Others::default();
        o.start(&t.0, 0);
        // One second: process n of 10..30 used n ticks; 40 ended; 50 began and used 3.
        for pid in 10..30u32 {
            t.proc(pid, &format!("p{pid}"), 7, u64::from(pid), u64::from(pid));
        }
        t.gone(40);
        t.proc(50, "new", 9, 3, 1);
        let pct = |ticks: f64| hundredths(ticks * tick_ns * 100.0 / s as f64);
        let others: f64 = (10..30).map(f64::from).sum::<f64>() + 3.0;
        let host = pct(others) + 10.0 + 2.5;
        let r = o.others(&t.0, s, Some(host), &[(1, Some(10.0))]);
        assert!(
            r.named.iter().all(|p| p.pid != 1),
            "an observed process is not other"
        );
        let cpu: Vec<u32> = r.named[..NAMED].iter().map(|p| p.pid).collect();
        assert_eq!(cpu, (22..30).rev().collect::<Vec<_>>(), "the 8 busiest");
        assert!(
            r.named[NAMED..]
                .iter()
                .all(|p| p.rss_bytes >= 14 * sys::page_size())
        );
        assert_eq!(
            r.named.len() + r.rest_count as usize,
            21,
            "20 and the new one"
        );
        let sum = r.named.iter().filter_map(|p| p.cpu_pct).sum::<f64>() + r.rest_cpu_pct.unwrap();
        assert!((sum + 10.0 + r.unattributed_cpu_pct.unwrap() - host).abs() < 0.1);
        assert!((r.unattributed_cpu_pct.unwrap() - 2.5).abs() < 0.1);

        let r = o.others(&t.0, 2 * s, Some(host), &[(1, None)]);
        assert_eq!(
            r.unattributed_cpu_pct, None,
            "an observed process without CPU"
        );
        let r = Others::default().others(&t.0, s, Some(host), &[]);
        assert_eq!((r.rest_cpu_pct, r.unattributed_cpu_pct), (None, None));
    }
}
