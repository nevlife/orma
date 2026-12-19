//! The host's power sensors (design 20.17.6): every channel of a Jetson's INA3221 by its label,
//! read here, and the RAPL zones of x86, which only root may read and ormad sends.

use std::fs;
use std::path::{Path, PathBuf};

use orma_proto::msg::{Power, PowerMissing, PowerRail, PowerSource, RaplZone};

use super::numbered;

/// An INA3221 channel: its label, `in<n>_input` (mV) and `curr<n>_input` (mA).
pub struct Channel {
    label: String,
    mv: PathBuf,
    ma: PathBuf,
}

/// The labelled channels of every hwmon device named `ina3221`.
pub fn channels(root: &Path) -> Vec<Channel> {
    let mut out = Vec::new();
    for (_, dir) in numbered(&root.join("sys/class/hwmon"), "hwmon") {
        if fs::read_to_string(dir.join("name")).is_ok_and(|n| n.trim() == "ina3221") {
            for n in 1..=8 {
                if let Ok(label) = fs::read_to_string(dir.join(format!("in{n}_label"))) {
                    out.push(Channel {
                        label: label.trim().to_string(),
                        mv: dir.join(format!("in{n}_input")),
                        ma: dir.join(format!("curr{n}_input")),
                    });
                }
            }
        }
    }
    out
}

fn number(path: &Path) -> Option<f64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// What ormad's last window held of RAPL.
pub enum Rapl<'a> {
    /// No window from ormad.
    NoOrmad,
    /// No zone, or no earlier reading yet.
    Nothing,
    Zones(&'a [RaplZone]),
}

pub fn power(root: &Path, ina: &[Channel], rapl: &Rapl) -> Power {
    let mut rails: Vec<PowerRail> = ina
        .iter()
        .filter_map(|c| {
            Some(PowerRail {
                source: PowerSource::Ina3221,
                name: c.label.clone(),
                watts: number(&c.mv)? * number(&c.ma)? / 1e6,
            })
        })
        .collect();
    let mut missing = Vec::new();
    if ina.is_empty() {
        missing.push(PowerMissing {
            source: PowerSource::Ina3221,
            reason: "this machine has no INA3221 (a Jetson's power monitor)".into(),
        });
    } else if rails.is_empty() {
        missing.push(PowerMissing {
            source: PowerSource::Ina3221,
            reason: "the INA3221 channels did not read".into(),
        });
    }
    let has_rapl = root.join("sys/class/powercap/intel-rapl:0").exists();
    let reason = match rapl {
        _ if !has_rapl => Some("this machine has no RAPL zone (/sys/class/powercap)"),
        Rapl::NoOrmad => Some(
            "no window from ormad (not connected, or not sending windows): RAPL energy_uj is \
             readable by root only",
        ),
        Rapl::Nothing => Some("ormad read no RAPL zone, or has no earlier reading yet"),
        Rapl::Zones(zones) => {
            rails.extend(zones.iter().map(|z| PowerRail {
                source: PowerSource::Rapl,
                name: z.name.clone(),
                watts: z.watts,
            }));
            None
        }
    };
    missing.extend(reason.map(|r| PowerMissing {
        source: PowerSource::Rapl,
        reason: r.into(),
    }));
    Power { rails, missing }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_labelled_channel_and_the_rapl_zones_or_why_not() {
        let root = std::env::temp_dir().join(format!("orma_power_{}", std::process::id()));
        let put = |rel: &str, text: &str| {
            let p = root.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        };
        put("sys/class/hwmon/hwmon0/name", "acpitz\n");
        put("sys/class/hwmon/hwmon0/in1_label", "NOT_POWER\n");
        put("sys/class/hwmon/hwmon2/name", "ina3221\n");
        for (n, label, mv, ma) in [(1, "VDD_IN", 5000, 1200), (2, "VDD_CPU_GPU_CV", 5000, 400)] {
            put(
                &format!("sys/class/hwmon/hwmon2/in{n}_label"),
                &format!("{label}\n"),
            );
            put(
                &format!("sys/class/hwmon/hwmon2/in{n}_input"),
                &format!("{mv}\n"),
            );
            put(
                &format!("sys/class/hwmon/hwmon2/curr{n}_input"),
                &format!("{ma}\n"),
            );
        }
        let ina = channels(&root);
        let p = power(&root, &ina, &Rapl::NoOrmad);
        let rails: Vec<_> = p.rails.iter().map(|r| (r.name.as_str(), r.watts)).collect();
        assert_eq!(
            rails,
            [("VDD_IN", 6.0), ("VDD_CPU_GPU_CV", 2.0)],
            "not added together"
        );
        assert_eq!(p.missing[0].source, PowerSource::Rapl);
        assert!(p.missing[0].reason.contains("no RAPL"));

        put("sys/class/powercap/intel-rapl:0/name", "package-0\n");
        let none = power(&root, &[], &Rapl::NoOrmad);
        assert!(
            none.missing
                .iter()
                .any(|m| m.reason.contains("no window from ormad"))
        );
        assert!(
            none.missing
                .iter()
                .any(|m| m.source == PowerSource::Ina3221)
        );
        let zones = vec![RaplZone {
            name: "package-0".into(),
            watts: 21.5,
        }];
        let p = power(&root, &[], &Rapl::Zones(&zones));
        assert_eq!(p.rails.last().unwrap().watts, 21.5);
        assert!(p.missing.iter().all(|m| m.source != PowerSource::Rapl));
        fs::remove_dir_all(root).unwrap();
    }
}
