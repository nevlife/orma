//! What orma-collectd reads from `/proc`. Files of a process are opened
//! through `/proc/<pid>/root`, so a container's libraries are its own.

use std::collections::{HashMap, hash_map::Entry};
use std::fs::{self, File};
use std::os::unix::fs::FileExt;
use std::path::PathBuf;

use object::read::elf::ElfFile64;
use object::{Object, elf};
use orma_common::{RCL_EXECUTOR_ANCHORS, RCL_IPC_CONTRACT, RCLPY_CONTRACT};
use orma_proto::msg::{
    DeliveryProbe, ExecutorProbes, FastDdsShm, Library, ProcessRos, PublishAbi, Ros,
};

pub fn proc_path(pid: u32, rest: &str) -> PathBuf {
    PathBuf::from(format!("/proc/{pid}/{rest}"))
}

/// The fields after `comm`, numbered as proc(5) numbers them from 3.
pub struct Stat {
    pub comm: String,
    state: char,
    fields: Vec<u64>,
}

impl Stat {
    fn field(&self, n: usize) -> u64 {
        self.fields.get(n - 3).copied().unwrap_or(0)
    }
    pub fn starttime(&self) -> u64 {
        self.field(22)
    }
    /// A zombie has ended: only its parent has not collected it yet.
    pub fn ended(&self) -> bool {
        matches!(self.state, 'Z' | 'X')
    }
    pub fn minflt(&self) -> u64 {
        self.field(10)
    }
    pub fn majflt(&self) -> u64 {
        self.field(12)
    }
    /// utime plus stime, in clock ticks.
    pub fn cpu_ticks(&self) -> u64 {
        self.field(14) + self.field(15)
    }
    /// Resident pages.
    pub fn rss_pages(&self) -> u64 {
        self.field(24)
    }
    pub fn processor(&self) -> u32 {
        self.field(39) as u32
    }
    pub fn policy(&self) -> &'static str {
        match self.field(41) {
            0 => "other",
            1 => "fifo",
            2 => "rr",
            3 => "batch",
            5 => "idle",
            6 => "deadline",
            _ => "unknown",
        }
    }
    /// The real-time priority under `fifo` and `rr`, the nice value otherwise.
    pub fn prio(&self) -> i32 {
        match self.field(41) {
            1 | 2 => self.field(40) as i32,
            _ => self.field(19) as i64 as i32,
        }
    }
}

pub fn parse_stat(text: &str) -> Option<Stat> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    let mut rest = text[close + 1..].split_whitespace();
    let state = rest.next()?.chars().next()?;
    let numbers = rest.map(|f| f.parse::<i64>().map_or(0, |v| v as u64));
    let fields = std::iter::once(0).chain(numbers).collect();
    Some(Stat {
        comm: text[open + 1..close].to_string(),
        state,
        fields,
    })
}

pub fn stat(pid: u32) -> Option<Stat> {
    parse_stat(&fs::read_to_string(proc_path(pid, "stat")).ok()?)
}

pub fn task_stat(pid: u32, tid: u32) -> Option<Stat> {
    parse_stat(&fs::read_to_string(proc_path(pid, &format!("task/{tid}/stat"))).ok()?)
}

pub fn tids(pid: u32) -> Vec<u32> {
    let Ok(dir) = fs::read_dir(proc_path(pid, "task")) else {
        return Vec::new();
    };
    let mut tids: Vec<u32> = dir
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
        .collect();
    tids.sort_unstable();
    tids
}

/// Holds every file of /proc it reads, all small.
const KEPT_BUF: usize = 4096;

/// Files of `/proc` kept open across windows. A read is one pread from offset 0, which has the
/// kernel generate the whole file in one pass; the file of a thread or process that ended
/// answers ESRCH, also after its id is reused, and is let go.
#[derive(Default)]
pub struct Kept {
    files: HashMap<(u32, u32, &'static str), File>,
    buf: Vec<u8>,
}

impl Kept {
    /// `/proc/<pid>/task/<tid>/<name>`, or with `tid` 0 `/proc/<pid>/<name>`.
    pub fn read(&mut self, pid: u32, tid: u32, name: &'static str) -> Option<&str> {
        let key = (pid, tid, name);
        let file = match self.files.entry(key) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => {
                let rest = if tid == 0 {
                    name.to_string()
                } else {
                    format!("task/{tid}/{name}")
                };
                e.insert(File::open(proc_path(pid, &rest)).ok()?)
            }
        };
        self.buf.resize(KEPT_BUF, 0);
        if let Ok(n) = file.read_at(&mut self.buf, 0) {
            std::str::from_utf8(&self.buf[..n]).ok()
        } else {
            self.files.remove(&key);
            None
        }
    }

    /// Lets go of the files of a process's threads not in `tids` (sorted), or with `None` of
    /// all its files.
    pub fn retain(&mut self, pid: u32, tids: Option<&[u32]>) {
        self.files.retain(|&(p, t, _), _| {
            p != pid || tids.is_some_and(|ts| t == 0 || ts.binary_search(&t).is_ok())
        });
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.files.len()
    }
}

/// Cumulative on-CPU nanoseconds of a thread: the first field of `schedstat`.
pub fn schedstat_ns(text: &str) -> Option<u64> {
    text.split_whitespace().next()?.parse().ok()
}

/// RSS in bytes from `statm`: counters the kernel keeps, read without the target's `mmap_lock`.
pub fn statm_rss(text: &str) -> Option<u64> {
    let pages: u64 = text.split_whitespace().nth(1)?.parse().ok()?;
    Some(pages * crate::sys::page_size())
}

/// Resident memory in bytes from `status`, which, as `statm`, prints counters the kernel keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rss {
    pub total: u64,
    pub anon: u64,
    pub file: u64,
    pub shmem: u64,
}

pub fn status_rss(text: &str) -> Option<Rss> {
    let kib = |key: &str| -> Option<u64> {
        let v: u64 = text
            .lines()
            .find_map(|l| l.strip_prefix(key))?
            .split_whitespace()
            .next()?
            .parse()
            .ok()?;
        Some(v * 1024)
    };
    Some(Rss {
        total: kib("VmRSS:")?,
        anon: kib("RssAnon:")?,
        file: kib("RssFile:")?,
        shmem: kib("RssShmem:")?,
    })
}

/// PSS in bytes from `smaps_rollup`, a walk of every page table of the target under its
/// `mmap_lock`: only when a client asks for PSS.
pub fn rollup_pss(text: &str) -> Option<u64> {
    let kb: u64 = text
        .lines()
        .find_map(|l| l.strip_prefix("Pss:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    Some(kb * 1024)
}

/// `NSpid` of a `status` file: the id in each pid namespace, host first.
fn nspids(status: &str) -> Vec<u32> {
    status
        .lines()
        .find_map(|l| l.strip_prefix("NSpid:"))
        .map(|v| {
            v.split_whitespace()
                .filter_map(|x| x.parse().ok())
                .collect()
        })
        .unwrap_or_default()
}

/// The pid inside the process's own namespace when it differs from the host pid.
pub fn ns_pid(pid: u32) -> Option<u32> {
    let ids = nspids(&fs::read_to_string(proc_path(pid, "status")).ok()?);
    ids.last().copied().filter(|&ns| ns != pid)
}

/// The boottime offset of a time namespace's `timens_offsets`, in clock ticks.
fn boottime_ticks(offsets: &str, tick_hz: u64) -> i64 {
    offsets
        .lines()
        .find_map(|l| {
            let mut f = l.split_whitespace();
            (f.next()? == "boottime").then_some(())?;
            let ns =
                f.next()?.parse::<i128>().ok()? * 1_000_000_000 + f.next()?.parse::<i128>().ok()?;
            Some((ns * i128::from(tick_hz)).div_euclid(1_000_000_000) as i64)
        })
        .unwrap_or(0)
}

/// Whether `pid` started at `starttime` as the process itself reads it. /proc adds the reader's
/// time namespace boottime offset, and the shared memory file carries the process's own view.
pub fn started_at(pid: u32, starttime: u64) -> bool {
    let Some(host) = stat(pid).map(|s| s.starttime()) else {
        return false;
    };
    host == starttime
        || fs::read_to_string(proc_path(pid, "timens_offsets")).is_ok_and(|t| {
            host.wrapping_add_signed(boottime_ticks(&t, crate::sys::clock_ticks())) == starttime
        })
}

/// The host pid of the process a container knows as `ns_pid` and that started at `starttime`
///: an `LD_PRELOAD` file names it with the values the process sees.
pub fn host_pid(ns_pid: u32, starttime: u64) -> Option<u32> {
    fs::read_dir("/proc").ok()?.find_map(|e| {
        let pid: u32 = e.ok()?.file_name().to_str()?.parse().ok()?;
        started_at(pid, starttime).then_some(())?;
        let ids = nspids(&fs::read_to_string(proc_path(pid, "status")).ok()?);
        (ids.last() == Some(&ns_pid)).then_some(pid)
    })
}

/// The host tid of the thread a container knows as `ns_tid` in host process `pid`.
pub fn host_tid(pid: u32, ns_tid: u32) -> Option<u32> {
    tids(pid).into_iter().find(|&tid| {
        fs::read_to_string(proc_path(pid, &format!("task/{tid}/status")))
            .is_ok_and(|s| nspids(&s).last() == Some(&ns_tid))
    })
}

pub struct Mapping {
    pub start: u64,
    pub end: u64,
    pub exec: bool,
    pub offset: u64,
    pub path: String,
}

pub fn maps(pid: u32) -> Vec<Mapping> {
    let Ok(text) = fs::read_to_string(proc_path(pid, "maps")) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let (start, end) = f.next()?.split_once('-')?;
            let perms = f.next()?;
            let offset = u64::from_str_radix(f.next()?, 16).ok()?;
            let path = f.nth(2)?;
            path.starts_with('/').then(|| Mapping {
                start: u64::from_str_radix(start, 16).unwrap_or(0),
                end: u64::from_str_radix(end, 16).unwrap_or(0),
                exec: perms.as_bytes().get(2) == Some(&b'x'),
                offset,
                path: path.to_string(),
            })
        })
        .collect()
}

/// The Fast DDS segments of a process that maps the library. Fast DDS keeps the lock file
/// `<segment>_el` open in the process that made the segment, and only there (design 20.16.5).
pub fn fastdds_shm(pid: u32) -> Option<FastDdsShm> {
    let maps = maps(pid);
    let uses =
        |m: &Mapping| m.path.contains("/libfastrtps.so") || m.path.contains("/libfastdds.so");
    maps.iter().any(uses).then_some(())?;
    let open = fs::read_dir(proc_path(pid, "fd")).ok()?;
    let open = open.filter_map(|e| {
        fs::read_link(e.ok()?.path())
            .ok()?
            .into_os_string()
            .into_string()
            .ok()
    });
    Some(segments(&maps, &open.collect::<Vec<_>>()))
}

fn segments(maps: &[Mapping], open: &[String]) -> FastDdsShm {
    let mut shm = FastDdsShm {
        own_bytes: Vec::new(),
        opened: 0,
    };
    for m in maps {
        let Some(name) = m.path.strip_prefix("/dev/shm/") else {
            continue;
        };
        if !fastdds_segment(name) {
            continue;
        }
        if open.iter().any(|o| o.strip_suffix("_el") == Some(&m.path)) {
            shm.own_bytes.push(m.end - m.start);
        } else {
            shm.opened += 1;
        }
    }
    shm
}

/// `fastdds_<hex id>`, or `fastrtps_<hex id>` before Fast DDS 3: not a port, lock or semaphore.
pub fn fastdds_segment(name: &str) -> bool {
    name.strip_prefix("fastdds_")
        .or_else(|| name.strip_prefix("fastrtps_"))
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// A mapped file as the process sees it.
pub fn read_mapped(pid: u32, path: &str) -> Option<Vec<u8>> {
    fs::read(proc_path(pid, &format!("root{path}"))).ok()
}

fn environ_var(pid: u32, name: &str) -> Option<String> {
    let env = fs::read(proc_path(pid, "environ")).ok()?;
    env.split(|b| *b == 0).find_map(|kv| {
        let v = kv.strip_prefix(name.as_bytes())?.strip_prefix(b"=")?;
        Some(String::from_utf8_lossy(v).into_owned())
    })
}

/// The libraries of `paths` that orma's points are in, and the rmw among them. Fast DDS's two
/// rmws share a helper library, and `librmw_dds_common` has type support libraries of rmw names.
fn attached<'a>(paths: impl Iterator<Item = &'a str>) -> (Vec<&'a str>, Option<String>) {
    const LIBRARIES: [&str; 9] = [
        "libtracetools.so",
        "librcl.so",
        "librclcpp.so",
        "librmw_implementation.so",
        "libflux_ffi.so",
        "libfastrtps.so",
        "libfastdds.so",
        "libddsc.so",
        "libzenohc.so",
    ];
    let mut rmw = None;
    let mut found: Vec<&str> = paths
        .filter(|path| {
            let name = path.rsplit('/').next().unwrap_or(path);
            let implementation = name
                .strip_suffix(".so")
                .filter(|n| n.starts_with("librmw_") && n.ends_with("_cpp"))
                .filter(|n| !n.contains("__") && !n.ends_with("_shared_cpp"));
            if let Some(n) = implementation {
                rmw = n.strip_prefix("lib").map(str::to_string);
            }
            implementation.is_some() || LIBRARIES.iter().any(|l| versioned(l)(name))
        })
        .collect();
    found.sort_unstable();
    found.dedup();
    (found, rmw)
}

/// What a recording's meta says of a ROS process: the libraries that its values come through.
pub fn process_ros(pid: u32, starttime: u64, ros: Ros) -> ProcessRos {
    let maps = maps(pid);
    let (paths, rmw) = attached(maps.iter().map(|m| m.path.as_str()));
    let build_id = |path: &str| {
        let file = fs::File::open(proc_path(pid, &format!("root{path}"))).ok()?;
        let cache = object::ReadCache::new(file);
        let id = object::File::parse(&cache).ok()?.build_id().ok()??;
        Some(id.iter().map(|b| format!("{b:02x}")).collect())
    };
    let libraries = paths
        .into_iter()
        .map(|path| Library {
            path: path.into(),
            build_id: build_id(path),
        })
        .collect();
    ProcessRos {
        pid,
        starttime,
        ros,
        rmw,
        libraries,
    }
}

fn needs(elf: &ElfFile64<'_>, prefix: &[u8]) -> bool {
    let Ok(table) = elf.elf_dynamic_table() else {
        return false;
    };
    table
        .iter()
        .any(|d| d.tag == elf::DT_NEEDED && table.string(d).is_ok_and(|s| s.starts_with(prefix)))
}

/// Whether a mapped file whose name `name` accepts exports every one of `symbols`.
fn exports_all(pid: u32, maps: &[Mapping], name: impl Fn(&str) -> bool, symbols: &[&str]) -> bool {
    let mut paths: Vec<&str> = maps
        .iter()
        .map(|m| m.path.as_str())
        .filter(|p| p.rsplit('/').next().is_some_and(&name))
        .collect();
    paths.dedup();
    paths.into_iter().any(|path| {
        let Some(data) = read_mapped(pid, path) else {
            return false;
        };
        let Ok(file) = object::File::parse(&*data) else {
            return false;
        };
        let Ok(exports) = file.exports() else {
            return false;
        };
        symbols
            .iter()
            .all(|a| exports.iter().any(|e| e.name() == a.as_bytes()))
    })
}

fn versioned(base: &'static str) -> impl Fn(&str) -> bool {
    move |n| {
        n.strip_prefix(base)
            .is_some_and(|v| v.is_empty() || v.starts_with('.'))
    }
}

/// ormad's choice for the process (its `libs::executor_probes`): the `rcl_executor` probes when a
/// mapped `librcl_executor.so` exports every anchor.
fn executor_probes(pid: u32, maps: &[Mapping]) -> ExecutorProbes {
    if exports_all(
        pid,
        maps,
        versioned("librcl_executor.so"),
        &RCL_EXECUTOR_ANCHORS,
    ) {
        ExecutorProbes::RclExecutor
    } else {
        ExecutorProbes::Stock
    }
}

/// The delivery path probes ormad attaches to the process (docs/instrumentation.md 2.13).
fn delivery_probes(pid: u32, maps: &[Mapping]) -> Vec<DeliveryProbe> {
    let rcl = |n: &str| n == "librcl.so";
    let rclpy = |n: &str| n.starts_with("_rclpy_pybind11.") && n.ends_with(".so");
    [
        (
            DeliveryProbe::Broker,
            exports_all(pid, maps, rcl, &[RCL_IPC_CONTRACT]),
        ),
        (
            DeliveryProbe::Loan,
            exports_all(pid, maps, rcl, &["rcl_borrow_loaned_message"]),
        ),
        (
            DeliveryProbe::ZenohShm,
            exports_all(
                pid,
                maps,
                versioned("libzenohc.so"),
                &["z_bytes_from_shm_mut"],
            ),
        ),
        (
            DeliveryProbe::Rclpy,
            exports_all(pid, maps, rclpy, &[RCLPY_CONTRACT]),
        ),
    ]
    .into_iter()
    .filter_map(|(p, on)| on.then_some(p))
    .collect()
}

/// The process's ROS as the distro check decides it; `None` when it maps no `libtracetools.so`.
pub fn ros(pid: u32) -> Option<Ros> {
    let maps = maps(pid);
    let lib = |name: &str| {
        maps.iter()
            .find(|m| m.path.rsplit('/').next() == Some(name))
            .map(|m| m.path.clone())
    };
    let tracetools = lib("libtracetools.so")?;
    let distro = environ_var(pid, "ROS_DISTRO")
        .or_else(|| {
            let rest = tracetools.strip_prefix("/opt/ros/")?;
            Some(rest.split('/').next()?.to_string())
        })
        .unwrap_or_else(|| "unknown".into());
    let tt = read_mapped(pid, &tracetools);
    let tracetools_lttng = tt
        .as_deref()
        .and_then(|d| ElfFile64::parse(d).ok())
        .is_some_and(|e| needs(&e, b"liblttng-ust"));
    let rclcpp = lib("librclcpp.so").and_then(|p| read_mapped(pid, &p));
    let gated_register = rclcpp
        .as_deref()
        .and_then(|d| object::File::parse(d).ok())
        .and_then(|f| f.imports().ok())
        .is_some_and(|imports| {
            imports
                .iter()
                .any(|i| i.name() == b"ros_trace_do_rclcpp_callback_register")
        });
    Some(Ros {
        publish_abi: if distro == "humble" {
            PublishAbi::Rcl
        } else {
            PublishAbi::Rmw
        },
        distro,
        tracetools_lttng,
        gated_register,
        executor_probes: Some(executor_probes(pid, &maps)),
        delivery_probes: delivery_probes(pid, &maps),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As read from the process of a subscriber with `rmw_fastrtps_cpp` 9.4.11.
    #[test]
    fn the_segment_whose_lock_file_is_open_is_the_process_s_own() {
        let map = |path: &str| Mapping {
            start: 0x1000,
            end: 0x1000 + 0x87000,
            exec: false,
            offset: 0,
            path: format!("/dev/shm/{path}"),
        };
        let maps = [
            map("fastdds_69695f360d7a1597"),
            map("fastdds_b1861cce635de0cd"),
            map("fastdds_port30161"),
            map("fastrtps_0123456789abcdef"),
            map("flux.v6.x"),
        ];
        let open = ["fastdds_69695f360d7a1597_el", "fastdds_port30161_el"];
        let open = open.map(|f| format!("/dev/shm/{f}"));
        let shm = segments(&maps, &open);
        assert_eq!((shm.own_bytes, shm.opened), (vec![0x87000], 2));
        assert!(
            fastdds_shm(std::process::id()).is_none(),
            "no Fast DDS here"
        );
    }

    /// A child its parent has not waited for is a zombie: ended, though `/proc` still lists it.
    #[test]
    fn a_zombie_has_ended() {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        let zombie = (0..2000).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(1));
            stat(pid).is_some_and(|s| s.ended())
        });
        assert!(zombie);
        assert!(!stat(std::process::id()).unwrap().ended());
        child.wait().unwrap();
        let text = "7 (a b) Z 1 7 7 0 -1 4 0 0 0 0 0 0 0 0 20 0 1 0 99";
        let s = parse_stat(text).unwrap();
        assert!(s.ended() && s.comm == "a b" && s.starttime() == 99);
    }

    #[test]
    fn a_process_names_its_rmw_and_the_libraries_of_the_points() {
        let paths = [
            "/ros/lib/librcl.so",
            "/ros/lib/librcl.so",
            "/ros/lib/librmw_dds_common__rosidl_typesupport_cpp.so",
            "/ros/lib/librmw_fastrtps_shared_cpp.so",
            "/ros/lib/librmw_fastrtps_cpp.so",
            "/ros/lib/libfastdds.so.3.6",
            "/usr/lib/libc.so.6",
        ];
        let (found, rmw) = attached(paths.into_iter());
        assert_eq!(rmw.as_deref(), Some("rmw_fastrtps_cpp"));
        assert_eq!(found, [paths[5], paths[0], paths[4]]);
        assert_eq!(attached(["/usr/lib/libc.so.6"].into_iter()), (vec![], None));
    }

    #[test]
    fn rss_parts_from_status() {
        let text = "Name:\tx\nVmRSS:\t    300 kB\nRssAnon:\t    100 kB\nRssFile:\t    \
                    150 kB\nRssShmem:\t     50 kB\n";
        let r = status_rss(text).unwrap();
        assert_eq!(
            (r.total, r.anon, r.file, r.shmem),
            (300 << 10, 100 << 10, 150 << 10, 50 << 10)
        );
        assert_eq!(status_rss("VmRSS:\t1 kB\n"), None);
        let me = std::process::id();
        let r = status_rss(&fs::read_to_string(proc_path(me, "status")).unwrap()).unwrap();
        assert_eq!(r.total, r.anon + r.file + r.shmem);
    }

    #[test]
    fn kept_files_reread_and_let_go() {
        let me = std::process::id();
        let mut k = Kept::default();
        let a = parse_stat(k.read(me, 0, "stat").unwrap()).unwrap();
        assert_eq!(a.starttime(), stat(me).unwrap().starttime());
        assert!(statm_rss(k.read(me, 0, "statm").unwrap()).unwrap() > 0);
        let child = std::thread::spawn(|| {
            let link = fs::read_link("/proc/thread-self").unwrap();
            let tid: u32 = link.file_name().unwrap().to_str().unwrap().parse().unwrap();
            let mut k = Kept::default();
            let me = std::process::id();
            assert!(schedstat_ns(k.read(me, tid, "schedstat").unwrap()).is_some());
            (tid, k)
        });
        let (tid, mut k2) = child.join().unwrap();
        // join returns when the thread clears its tid, a little before the kernel releases it.
        let gone = (0..1000).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(1));
            k2.read(me, tid, "schedstat").is_none()
        });
        assert!(gone, "ended thread");
        assert_eq!(k2.len(), 0);
        k.read(me, 0, "statm");
        k.retain(me, Some(&[]));
        assert_eq!(k.len(), 2);
        k.retain(me, None);
        assert_eq!(k.len(), 0);
    }

    #[test]
    fn starttime_in_a_time_namespace() {
        assert_eq!(boottime_ticks("monotonic 0 0\nboottime 0 0\n", 100), 0);
        assert_eq!(
            boottime_ticks("monotonic 5 0\nboottime 86400 500000000\n", 100),
            8_640_050
        );
        assert_eq!(boottime_ticks("boottime -1 0\n", 100), -100);
        let me = std::process::id();
        let st = stat(me).unwrap().starttime();
        assert!(started_at(me, st));
        assert!(!started_at(me, st + 1));
    }

    #[test]
    fn pss_from_rollup() {
        let text =
            "00400000-7fff [rollup]\nRss:                3700 kB\nPss:                1234 kB\n";
        assert_eq!(rollup_pss(text), Some(1234 * 1024));
    }
}
