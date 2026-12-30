//! `orma-analyze DIR`: the analysis behind `orma analyze`.

use std::path::PathBuf;
use std::process::ExitCode;

use orma_collectd::analyze::{View, parse_chain, recording_dir, run};

const USAGE: &str = "usage: orma-analyze RECORDING_DIR [--chain NAME=t1,t2,...[:first]]... \
                     [--latest-node REGEX]... [--json] [--summary | --only SECTION,...] [--node REGEX]";

fn main() -> ExitCode {
    let mut dir = None;
    let mut chains = Vec::new();
    let mut view = View::default();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--json" {
            view.json = true;
            continue;
        }
        if a == "--summary" {
            view.summary = true;
            continue;
        }
        if !a.starts_with("--") && dir.is_none() {
            dir = Some(PathBuf::from(a));
            continue;
        }
        let (name, value) = match a.split_once('=') {
            Some((name, value)) => (name.to_string(), Some(value.to_string())),
            None => (a, args.next()),
        };
        let set = match (name.as_str(), value) {
            ("--chain", Some(v)) => parse_chain(&v).map(|c| chains.push(c)),
            ("--latest-node", Some(v)) => {
                view.latest_nodes.push(v);
                Ok(())
            }
            ("--only", Some(v)) => view.set_only(&v),
            ("--node", Some(v)) => view.set_node(&v),
            _ => Err(USAGE.into()),
        };
        if let Err(e) = set {
            eprintln!("orma-analyze: {e}");
            return ExitCode::from(2);
        }
    }
    let Some(dir) = dir else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    if view.summary && !view.only.is_empty() {
        eprintln!("orma-analyze: --summary has its own sections: give it or --only");
        return ExitCode::from(2);
    }
    match recording_dir(&dir).and_then(|dir| Ok((run(&dir, chains, &view)?, dir))) {
        Ok((report, dir)) => {
            print!("{}", report.text);
            if view.json {
                return ExitCode::SUCCESS;
            }
            println!(
                "\n{} records, {} windows; per-message and per-callback CSV in {}",
                report.records,
                report.windows,
                dir.join("analysis").display()
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("orma-analyze: {e}");
            ExitCode::FAILURE
        }
    }
}
