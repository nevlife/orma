//! The calls ormad makes outside std: `CLOCK_MONOTONIC` in nanoseconds, the clock of
//! `bpf_ktime_get_ns` and of every record (design 3.1), and ormad's own CPU time.
#![allow(unsafe_code)]

fn clock_ns(clock: libc::clockid_t) -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid out pointer for the call.
    unsafe { libc::clock_gettime(clock, &raw mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

pub fn mono_ns() -> u64 {
    clock_ns(libc::CLOCK_MONOTONIC)
}

/// `CLOCK_TAI - CLOCK_REALTIME`: whole seconds the kernel keeps, read across the two calls.
pub fn tai_real_ns() -> u64 {
    let d = clock_ns(libc::CLOCK_TAI).wrapping_sub(clock_ns(libc::CLOCK_REALTIME));
    (d.wrapping_add(500_000_000) / 1_000_000_000) * 1_000_000_000
}

/// The CPU time of every ormad thread, those that ended included.
pub fn cpu_ns() -> u64 {
    clock_ns(libc::CLOCK_PROCESS_CPUTIME_ID)
}

/// Resident set size from `/proc/self/statm`.
pub fn rss_bytes() -> Option<u64> {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    // SAFETY: sysconf has no preconditions.
    Some(pages * unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64)
}

pub fn real_ns() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64)
}

/// A Jetson's EMC activity counter and clock (debugfs, read through `CAP_DAC_READ_SEARCH`).
/// `mc_all` is in kHz of the EMC clock, so its share of the clock is the utilization.
pub fn memory_bus() -> Option<orma_proto::msg::MemoryBus> {
    memory_bus_in(std::path::Path::new("/sys/kernel/debug"))
}

fn memory_bus_in(debugfs: &std::path::Path) -> Option<orma_proto::msg::MemoryBus> {
    let read = |p: &str| -> Option<u64> {
        std::fs::read_to_string(debugfs.join(p))
            .ok()?
            .trim()
            .parse()
            .ok()
    };
    let active_khz = read("cactmon/mc_all")?;
    let clock_hz = read("bpmp/debug/clk/emc/rate")?;
    // A clock below 1 kHz has no share to give; dividing by it would send inf, which JSON
    // writes as null and the reader refuses.
    let clock_khz = std::num::NonZeroU64::new(clock_hz / 1000)?;
    Some(orma_proto::msg::MemoryBus {
        util_pct: active_khz as f64 * 100.0 / clock_khz.get() as f64,
        clock_mhz: (clock_hz / 1_000_000) as u32,
        gbps: None,
    })
}

/// One RAPL zone's energy counter: `energy_uj`, which only root may read, wraps at
/// `max_energy_range_uj`.
pub struct RaplReading {
    pub name: String,
    pub uj: u64,
    pub max_uj: u64,
}

pub fn rapl() -> Vec<RaplReading> {
    rapl_in(std::path::Path::new("/sys/class/powercap"))
}

/// Every `intel-rapl:<n>` zone and `intel-rapl:<n>:<m>` subzone, a subzone named under its zone
/// (`package-0/core`); a zone whose files do not read is left out.
fn rapl_in(dir: &std::path::Path) -> Vec<RaplReading> {
    let read = |p: std::path::PathBuf| std::fs::read_to_string(p).ok();
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let file = e.file_name().to_string_lossy().into_owned();
        let Some(rest) = file.strip_prefix("intel-rapl:") else {
            continue;
        };
        let path = dir.join(&file);
        let (Some(name), Some(uj), Some(max)) = (
            read(path.join("name")),
            read(path.join("energy_uj")).and_then(|t| t.trim().parse().ok()),
            read(path.join("max_energy_range_uj")).and_then(|t| t.trim().parse().ok()),
        ) else {
            continue;
        };
        let name = match rest.split_once(':') {
            Some((zone, _)) => match read(dir.join(format!("intel-rapl:{zone}/name"))) {
                Some(parent) => format!("{}/{}", parent.trim(), name.trim()),
                None => continue,
            },
            None => name.trim().to_string(),
        };
        out.push(RaplReading {
            name,
            uj,
            max_uj: max,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// The mean watts of each zone since `prev` (energy by name), over `window_ns`; null without a
/// zone or an earlier reading.
pub fn rapl_watts(
    prev: &std::collections::BTreeMap<String, u64>,
    now: &[RaplReading],
    window_ns: u64,
) -> Option<Vec<orma_proto::msg::RaplZone>> {
    let zones: Vec<_> = now
        .iter()
        .filter_map(|z| {
            let p = *prev.get(&z.name)?;
            let used = if z.uj >= p {
                z.uj - p
            } else {
                z.uj + z.max_uj - p
            };
            Some(orma_proto::msg::RaplZone {
                name: z.name.clone(),
                watts: used as f64 * 1e3 / window_ns.max(1) as f64,
            })
        })
        .collect();
    (!zones.is_empty()).then_some(zones)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rapl_zones_by_name_and_their_watts_across_a_wrap() {
        let dir = std::env::temp_dir().join(format!("orma_rapl_{}", std::process::id()));
        let zone = |z: &str, name: &str, uj: u64| {
            let d = dir.join(format!("intel-rapl:{z}"));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("name"), format!("{name}\n")).unwrap();
            std::fs::write(d.join("energy_uj"), format!("{uj}\n")).unwrap();
            std::fs::write(d.join("max_energy_range_uj"), "1000000\n").unwrap();
        };
        zone("0", "package-0", 900_000);
        zone("0:0", "core", 10_000);
        std::fs::create_dir_all(dir.join("intel-rapl")).unwrap(); // the control type, no zone
        let first = rapl_in(&dir);
        let names: Vec<_> = first.iter().map(|z| z.name.as_str()).collect();
        assert_eq!(names, ["package-0", "package-0/core"]);
        let prev = first.iter().map(|z| (z.name.clone(), z.uj)).collect();
        assert_eq!(
            rapl_watts(&std::collections::BTreeMap::new(), &first, 1),
            None
        );
        // One second: the package counter wrapped at 1 J after 0.3 J, the core used 0.5 J.
        zone("0", "package-0", 200_000);
        zone("0:0", "core", 510_000);
        let w = rapl_watts(&prev, &rapl_in(&dir), 1_000_000_000).unwrap();
        assert!(
            (w[0].watts - 0.3).abs() < 1e-9 && (w[1].watts - 0.5).abs() < 1e-9,
            "{w:?}"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn debugfs(name: &str, mc_all: &str, rate: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("orma_{name}_{}", std::process::id()));
        for (file, text) in [
            ("cactmon/mc_all", mc_all),
            ("bpmp/debug/clk/emc/rate", rate),
        ] {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        dir
    }

    #[test]
    fn memory_bus_is_the_counter_over_the_clock() {
        let dir = debugfs("emc", "831000\n", "3199000000\n");
        let b = memory_bus_in(&dir).unwrap();
        assert!((b.util_pct - 831_000.0 * 100.0 / 3_199_000.0).abs() < 1e-9);
        assert_eq!(b.clock_mhz, 3199);
        std::fs::remove_file(dir.join("cactmon/mc_all")).unwrap();
        assert_eq!(memory_bus_in(&dir), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_clock_below_1_khz_has_no_memory_bus() {
        let dir = debugfs("emc_zero", "831000\n", "0\n");
        assert_eq!(memory_bus_in(&dir), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
