//! The whole machine's CPU, memory and disk use (design 20.3), from `/proc` and `/sys/block`,
//! and the files of `/dev/shm`. Reading them arms nothing, so the `host` stream may run while
//! nobody watches windows.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use orma_proto::msg::{DevShm, Disk, Memory, ShmGroup, Usage};

/// Block devices that are memory, not disks.
const NOT_DISKS: [&str; 3] = ["loop", "ram", "zram"];
/// An eMMC's hardware boot and replay-protected areas, which `/sys/block` lists beside it.
const EMMC_AREAS: [&str; 2] = ["boot", "rpmb"];
/// `/proc/diskstats` counts 512-byte sectors whatever the device's sector size.
const SECTOR: f64 = 512.0;
/// One `lstat` each: a bound on the cost when something leaves files behind.
const DEV_SHM_MAX_FILES: usize = 4096;
/// Group names by file name prefix; Fast DDS 2.x names its files `fastrtps_`, 3.x `fastdds_`,
/// and its named semaphores are `sem.` and the same. iceoryx 1 is `iceoryx_mgmt`, iceoryx2
/// `iox2_`.
const SHM_GROUPS: [(&str, &[&str]); 4] = [
    (
        "fastdds",
        &["fastrtps_", "fastdds_", "sem.fastrtps_", "sem.fastdds_"],
    ),
    ("flux", &["flux."]),
    ("orma", &["orma."]),
    ("iceoryx", &["iceoryx", "iox"]),
];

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
        shmem_bytes: kib("Shmem:"),
    })
}

fn shm_group(name: &str) -> &'static str {
    SHM_GROUPS
        .iter()
        .find(|(_, prefixes)| prefixes.iter().any(|p| name.starts_with(p)))
        .map_or("other", |(group, _)| group)
}

/// A file that holds data, not a port, lock or semaphore: Fast DDS's `<domain>_<hex id>`
/// segments; for the other groups every file.
fn shm_segment(group: &str, name: &str) -> bool {
    if group != "fastdds" {
        return true;
    }
    name.split_once('_')
        .is_some_and(|(_, id)| !id.is_empty() && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Name, size and allocated size of each regular file, the first `DEV_SHM_MAX_FILES`.
fn dev_shm(files: impl Iterator<Item = (String, u64, u64)>, truncated: bool) -> DevShm {
    let mut total = DevShm {
        files: 0,
        bytes: 0,
        allocated_bytes: 0,
        truncated,
        groups: Vec::new(),
    };
    let mut groups: BTreeMap<&str, ShmGroup> = BTreeMap::new();
    for (name, bytes, allocated) in files {
        let group = shm_group(&name);
        let g = groups.entry(group).or_insert_with(|| ShmGroup {
            name: group.into(),
            files: 0,
            bytes: 0,
            allocated_bytes: 0,
            segments: 0,
            min_file_bytes: None,
            max_file_bytes: None,
        });
        for (files, b, a) in [
            (
                &mut total.files,
                &mut total.bytes,
                &mut total.allocated_bytes,
            ),
            (&mut g.files, &mut g.bytes, &mut g.allocated_bytes),
        ] {
            *files += 1;
            *b += bytes;
            *a += allocated;
        }
        if shm_segment(group, &name) {
            g.segments += 1;
            g.min_file_bytes = Some(g.min_file_bytes.map_or(bytes, |m| m.min(bytes)));
            g.max_file_bytes = Some(g.max_file_bytes.map_or(bytes, |m| m.max(bytes)));
        }
    }
    total.groups = groups.into_values().collect();
    total
}

fn read_dev_shm(root: &Path) -> Option<DevShm> {
    let entries = fs::read_dir(root.join("dev/shm")).ok()?;
    let mut files = Vec::new();
    let mut truncated = false;
    for e in entries.flatten() {
        if files.len() == DEV_SHM_MAX_FILES {
            truncated = true;
            break;
        }
        // A file removed since the listing is left out.
        let Ok(m) = e.metadata() else { continue };
        if m.is_file() {
            let name = e.file_name().to_string_lossy().into_owned();
            files.push((name, m.len(), m.blocks() * 512));
        }
    }
    Some(dev_shm(files.into_iter(), truncated))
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
            dev_shm: None,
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
        let mut usage = match &self.prev {
            Some(prev) => prev.until(&end, memory),
            None => Usage {
                cpu_pct: None,
                cpus: Vec::new(),
                memory,
                disks: Vec::new(),
                dev_shm: None,
            },
        };
        usage.dev_shm = read_dev_shm(&self.root);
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
    fn dev_shm_by_owner() {
        let root = tree("shm");
        fs::write(
            root.join("proc/meminfo"),
            MEMINFO.to_owned() + "Shmem: 2 kB\n",
        )
        .unwrap();
        fs::create_dir_all(root.join("dev/shm/dir")).unwrap();
        let files = [
            ("fastrtps_0a1b2c3d4e5f6071", 512 << 10),
            ("fastrtps_0a1b2c3d4e5f6071_el", 0),
            ("fastrtps_port7411", 4096),
            ("sem.fastrtps_port7411_mutex", 32),
            ("fastdds_ffee", 2 << 20),
            ("flux.v11.d0.cam", 100),
            ("orma.42.7", 10),
            ("iox2_x", 1),
            ("bob", 7),
        ];
        for (name, len) in files {
            fs::File::create(root.join("dev/shm").join(name))
                .unwrap()
                .set_len(len)
                .unwrap();
        }
        let u = Sampler::new(&root).sample(1);
        assert_eq!(u.memory.unwrap().shmem_bytes, Some(2048));
        let shm = u.dev_shm.unwrap();
        assert_eq!((shm.files, shm.truncated), (9, false), "not the directory");
        assert_eq!(shm.bytes, (512 << 10) + 4096 + 32 + (2 << 20) + 118);
        let by: BTreeMap<&str, &ShmGroup> =
            shm.groups.iter().map(|g| (g.name.as_str(), g)).collect();
        let names: Vec<&str> = by.keys().copied().collect();
        assert_eq!(names, ["fastdds", "flux", "iceoryx", "orma", "other"]);
        let f = by["fastdds"];
        assert_eq!(
            (f.files, f.segments),
            (5, 2),
            "ports, locks, semaphores aside"
        );
        assert_eq!(
            (f.min_file_bytes, f.max_file_bytes),
            (Some(512 << 10), Some(2 << 20))
        );
        assert_eq!((by["other"].files, by["other"].bytes), (1, 7));
        assert!(
            f.allocated_bytes < f.bytes,
            "a file set to a length holds no pages"
        );
        assert_eq!(meminfo(MEMINFO).unwrap().shmem_bytes, None);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn dev_shm_stops_at_its_bound() {
        let root = tree("shm_bound");
        fs::create_dir_all(root.join("dev/shm")).unwrap();
        for i in 0..=DEV_SHM_MAX_FILES {
            fs::File::create(root.join(format!("dev/shm/f{i}"))).unwrap();
        }
        let shm = read_dev_shm(&root).unwrap();
        assert_eq!((shm.files, shm.truncated), (DEV_SHM_MAX_FILES as u64, true));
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
