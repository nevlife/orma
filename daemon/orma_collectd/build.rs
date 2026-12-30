//! `ORMA_VERSION`: the package version and, in orma's own checkout, the commit that the binaries
//! were built from: `0.1.0+0123456789ab`, with `.dirty` when their sources differ from it.

use std::path::Path;
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// `None` outside a checkout of orma: a copy inside another repository has that one's commits.
fn commit() -> Option<String> {
    const SOURCES: [&str; 6] = [
        "src",
        "build.rs",
        "Cargo.toml",
        "../../common",
        "../../Cargo.toml",
        "../../Cargo.lock",
    ];
    let top = git(&["rev-parse", "--show-toplevel"])?;
    if Path::new(&top).canonicalize().ok()? != Path::new("../..").canonicalize().ok()? {
        return None;
    }
    for path in SOURCES {
        println!("cargo::rerun-if-changed={path}");
    }
    let log = git(&["rev-parse", "--git-path", "logs/HEAD"])?;
    println!("cargo::rerun-if-changed={log}");
    let head = git(&["rev-parse", "--short=12", "HEAD"])?;
    let mut status = vec!["status", "--porcelain", "--"];
    status.extend(SOURCES);
    let dirty = !git(&status)?.is_empty();
    Some(format!("+{head}{}", if dirty { ".dirty" } else { "" }))
}

fn main() {
    let commit = commit().unwrap_or_default();
    println!(
        "cargo::rustc-env=ORMA_VERSION={}{commit}",
        env!("CARGO_PKG_VERSION")
    );
}
