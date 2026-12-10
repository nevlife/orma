//! The whole machine's CPU, memory and disk use (design 20.3), from `/proc` and `/sys/block`.
//! Reading them arms nothing, so the `host` stream may run while nobody watches windows.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use orma_proto::msg::{Disk, Memory, Usage};

/// Block devices that are memory, not disks.
const NOT_DISKS: [&str; 3] = ["loop", "ram", "zram"];
/// An eMMC's hardware boot and replay-protected areas, which `/sys/block` lists beside it.
const EMMC_AREAS: [&str; 2] = ["boot", "rpmb"];
/// `/proc/diskstats` counts 512-byte sectors whatever the device's sector size.
const SECTOR: f64 = 512.0;

/// Busy and total jiffies by CPU number. Busy leaves out idle and iowait; total leaves out guest
/// and `guest_nice`, which user and nice already hold.
fn proc_stat(text: &str) -> BTreeMap<u32, (u64, u64)> {
    text.lines()
        .filter_map(|l| {
            let rest = l.strip_prefix("cpu")?;
            let (n, fields) = rest.split_once(' ')?;
            let n = n.parse().ok()?;
            let f: Vec<u64> = fields
                .split_whitespace()
                .map_while(|v| v.parse().ok())
                .collect();
            let total: u64 = f.iter().take(8).sum();
            let idle = f.get(3)? + f.get(4).copied().unwrap_or(0);
            Some((n, (total - idle, total)))
        })
        .collect()
}

/// Sectors read and written by device name, for the names in `disks`.
fn diskstats(text: &str, disks: &[String]) -> BTreeMap<String, (u64, u64)> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let name = (*f.get(2)?).to_string();
            if !disks.contains(&name) {
                return None;
            }
            Some((name, (f.get(5)?.parse().ok()?, f.get(9)?.parse().ok()?)))
        })
        .collect()
}

fn meminfo(text: &str) -> Option<Memory> {
    let kib = |key: &str| -> Option<u64> {
        let line = text.lines().find(|l| l.starts_with(key))?;
        Some(
            line[key.len()..]
                .split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()?
                * 1024,
        )
    };
    Some(Memory {
        total_bytes: kib("MemTotal:")?,
        available_bytes: kib("MemAvailable:")?,
        swap_total_bytes: kib("SwapTotal:")?,
        swap_free_bytes: kib("SwapFree:")?,
    })
}

/// `/sys/block` holds whole devices only; partitions are below them.
fn whole_disks(root: &Path) -> Vec<String> {
    fs::read_dir(root.join("sys/block"))
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| !NOT_DISKS.iter().any(|p| n.starts_with(p)))
        .filter(|n| !(n.starts_with("mmcblk") && EMMC_AREAS.iter().any(|a| n.contains(a))))
        .collect()
}

struct Counters {
    at_ns: u64,
    cpus: BTreeMap<u32, (u64, u64)>,
    disks: BTreeMap<String, (u64, u64)>,
}

impl Counters {
    fn take(root: &Path, at_ns: u64) -> Counters {
        let read = |p: &str| fs::read_to_string(root.join(p)).unwrap_or_default();
        Counters {
            at_ns,
            cpus: proc_stat(&read("proc/stat")),
            disks: diskstats(&read("proc/diskstats"), &whole_disks(root)),
        }
    }

    fn until(&self, end: &Counters, memory: Option<Memory>) -> Usage {
        let s = end.at_ns.saturating_sub(self.at_ns).max(1) as f64 / 1e9;
        let size = end.cpus.keys().next_back().map_or(0, |n| *n as usize + 1);
        let mut cpus = vec![None; size];
        for (n, (busy, total)) in &end.cpus {
            let Some((b0, t0)) = self.cpus.get(n) else {
                continue;
            };
            let dt = total.saturating_sub(*t0);
            if dt > 0 {
                cpus[*n as usize] = Some(busy.saturating_sub(*b0) as f64 * 100.0 / dt as f64);
            }
        }
        let disks = end
            .disks
            .iter()
            .filter_map(|(name, (r, w))| {
                let (r0, w0) = self.disks.get(name)?;
                Some(Disk {
                    name: name.clone(),
                    read_bps: r.saturating_sub(*r0) as f64 * SECTOR / s,
                    write_bps: w.saturating_sub(*w0) as f64 * SECTOR / s,
                })
            })
            .collect();
        Usage {
            cpu_pct: Some(cpus.iter().flatten().sum()),
            cpus,
            memory,
            disks,
        }
    }
}

/// Usage from one sample to the next.
pub struct Sampler {
    root: PathBuf,
    prev: Option<Counters>,
}

impl Sampler {
    pub fn new(root: impl Into<PathBuf>) -> Sampler {
        Sampler {
            root: root.into(),
            prev: None,
        }
    }

    pub fn started(&self) -> bool {
        self.prev.is_some()
    }

    pub fn start(&mut self, at_ns: u64) {
        if self.prev.is_none() {
            self.prev = Some(Counters::take(&self.root, at_ns));
        }
    }

    pub fn stop(&mut self) {
        self.prev = None;
    }

    /// Since the last sample; without one, memory only.
    pub fn sample(&mut self, at_ns: u64) -> Usage {
        let end = Counters::take(&self.root, at_ns);
        let memory =
            meminfo(&fs::read_to_string(self.root.join("proc/meminfo")).unwrap_or_default());
        let usage = match &self.prev {
            Some(prev) => prev.until(&end, memory),
            None => Usage {
                cpu_pct: None,
                cpus: Vec::new(),
                memory,
                disks: Vec::new(),
            },
        };
        self.prev = Some(end);
        usage
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAT: &str = "cpu  100 0 100 800 0 0 0 0 0 0
cpu0 50 0 50 400 0 0 0 0 0 0
cpu2 50 0 50 380 20 0 0 0 5 0
intr 1 2 3
";

    const DISKSTATS: &str = "   7       0 loop0 10 0 80 0 0 0 0 0 0 0 0 0 0 0 0 0 0
 259       0 nvme0n1 100 0 2000 50 10 0 400 30 0 70 80 0 0 0 0 0 0
 259       1 nvme0n1p1 90 0 1800 40 10 0 400 30 0 60 70 0 0 0 0 0 0
";

    const MEMINFO: &str = "MemTotal:       64321640 kB
MemFree:        49810000 kB
MemAvailable:   59963000 kB
SwapTotal:       2097148 kB
SwapFree:        2097148 kB
";

    fn tree(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("orma_usage_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for d in [
            "proc",
            "sys/block/nvme0n1/nvme0n1p1",
            "sys/block/loop0",
            "sys/block/zram0",
            "sys/block/mmcblk0boot0",
            "sys/block/mmcblk0rpmb",
        ] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        dir
    }

    #[test]
    fn parses_proc() {
        let s = proc_stat(STAT);
        assert_eq!(s.len(), 2, "the summary line is not a CPU");
        assert_eq!(s[&0], (100, 500));
        assert_eq!(s[&2], (100, 500), "iowait is idle, guest is in user");
        let d = diskstats(DISKSTATS, &["nvme0n1".into()]);
        assert_eq!(d.len(), 1);
        assert_eq!(d["nvme0n1"], (2000, 400));
        let m = meminfo(MEMINFO).unwrap();
        assert_eq!(m.total_bytes, 64_321_640 * 1024);
        assert_eq!(m.available_bytes, 59_963_000 * 1024);
        assert_eq!(meminfo("MemTotal: 1 kB\n"), None);
    }

    #[test]
    fn usage_over_a_window() {
        let root = tree("window");
        let put = |p: &str, t: &str| fs::write(root.join(p), t).unwrap();
        put("proc/stat", STAT);
        put("proc/diskstats", DISKSTATS);
        put("proc/meminfo", MEMINFO);
        let mut s = Sampler::new(&root);
        let first = s.sample(1_000_000_000);
        assert_eq!((first.cpu_pct, first.cpus.len()), (None, 0));
        assert!(first.memory.is_some());
        let busier = STAT
            .replace("cpu0 50 0 50 400", "cpu0 100 0 50 450")
            .replace("cpu2 50 0 50 380 20", "cpu2 50 0 50 480 20");
        put("proc/stat", &(busier + "cpu3 1 0 0 1 0 0 0 0 0 0\n"));
        put(
            "proc/diskstats",
            &DISKSTATS.replace("100 0 2000 50 10 0 400", "100 0 3000 50 10 0 2400"),
        );
        let u = s.sample(1_500_000_000);
        assert_eq!(
            u.cpus,
            [Some(50.0), None, Some(0.0), None],
            "cpu3 came up within it"
        );
        assert_eq!(u.cpu_pct, Some(50.0));
        assert_eq!(
            u.disks.len(),
            1,
            "no partitions, loop, zram or eMMC boot areas"
        );
        let d = &u.disks[0];
        assert_eq!(
            (d.name.as_str(), d.read_bps, d.write_bps),
            ("nvme0n1", 1000.0 * 512.0 * 2.0, 2000.0 * 512.0 * 2.0)
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn this_host() {
        let mut s = Sampler::new("/");
        s.start(crate::sys::mono_ns());
        std::thread::sleep(std::time::Duration::from_millis(200));
        let u = s.sample(crate::sys::mono_ns());
        println!("{}", serde_json::to_string(&u).unwrap());
        assert!(u.cpu_pct.is_some() && !u.cpus.is_empty());
        assert!(u.memory.is_some_and(|m| m.available_bytes <= m.total_bytes));
    }
}
