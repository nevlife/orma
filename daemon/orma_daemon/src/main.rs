use std::{
    env, fs,
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    process::ExitCode,
    thread,
    time::{Duration, Instant},
};

use ormad::{
    daemon::Daemon,
    probes::{Kernel, Result},
    procs, text,
};

// --socket and --group let tests serve beside an installed ormad, on hosts without the group.
const USAGE: &str = "usage:
  ormad [--socket PATH] [--group NAME]       serve orma-collectd
  ormad --pid PID|--all [--interval S] [--lib PATH]...
                                             print a callback table per window";

const SOCKET: &str = "/run/orma/ormad.sock";

enum Mode {
    Serve {
        socket: PathBuf,
        group: String,
    },
    Text {
        pid: Option<u32>,
        interval: f64,
        libs: Vec<PathBuf>,
    },
}

fn parse() -> Result<Mode> {
    let mut socket = PathBuf::from(SOCKET);
    let mut group = "orma".to_string();
    let mut pids = Vec::new();
    let mut all = false;
    let mut interval = 1.0;
    let mut libs = Vec::new();
    let mut it = env::args().skip(1);
    while let Some(a) = it.next() {
        let mut value = || {
            it.next()
                .ok_or_else(|| format!("{a} needs a value\n{USAGE}"))
        };
        match a.as_str() {
            "--socket" => socket = PathBuf::from(value()?),
            "--group" => group = value()?,
            "--pid" => pids.push(value()?.parse::<u32>()?),
            "--all" => all = true,
            "--interval" => interval = value()?.parse()?,
            "--lib" => libs.push(PathBuf::from(value()?)),
            _ => return Err(format!("unknown argument {a}\n{USAGE}").into()),
        }
    }
    Ok(if all || !pids.is_empty() || !libs.is_empty() {
        if pids.len() > 1 {
            return Err(format!("the text mode takes one --pid\n{USAGE}").into());
        }
        Mode::Text {
            pid: pids.first().copied(),
            interval,
            libs,
        }
    } else {
        Mode::Serve { socket, group }
    })
}

/// The gid of `name` in /etc/group.
fn group_id(name: &str) -> Option<u32> {
    fs::read_to_string("/etc/group")
        .ok()?
        .lines()
        .find_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            (f.first() == Some(&name)).then(|| f.get(2)?.parse().ok())?
        })
}

/// The socket for orma-collectd: only root and the group's members connect (design 5.1).
fn listen(socket: &Path, group: &str) -> Result<UnixListener> {
    if let Some(dir) = socket.parent() {
        fs::create_dir_all(dir)?;
    }
    if socket.exists() {
        if UnixStream::connect(socket).is_ok() {
            return Err(format!("{}: another ormad serves it", socket.display()).into());
        }
        fs::remove_file(socket)?;
    }
    let l = UnixListener::bind(socket).map_err(|e| format!("{}: {e}", socket.display()))?;
    l.set_nonblocking(true)?;
    let gid = group_id(group).ok_or_else(|| format!("no group {group} in /etc/group"))?;
    std::os::unix::fs::chown(socket, None, Some(gid))?;
    fs::set_permissions(socket, fs::Permissions::from_mode(0o660))?;
    Ok(l)
}

/// Waits while another ormad exits: until it has detached its uprobes, each attach of this one
/// took about 1 s instead of 4 ms on an RT kernel (2026-12-20), so the probes came after the
/// windows that needed them. Past 10 min it starts anyway.
fn wait_for_exiting_ormads() {
    let deadline = Instant::now() + Duration::from_secs(600);
    let mut said = false;
    loop {
        let others = procs::exiting_ormads(std::process::id());
        if others.is_empty() {
            return;
        }
        if Instant::now() >= deadline {
            eprintln!("ormad: starting while ormad {others:?} still exits: probes attach slowly");
            return;
        }
        if !said {
            eprintln!("ormad: waiting for ormad {others:?} to exit");
            said = true;
        }
        thread::sleep(Duration::from_millis(200));
    }
}

fn run() -> Result<bool> {
    let mode = parse()?;
    wait_for_exiting_ormads();
    let k = Kernel::load()?;
    if let Err(why) = &k.sched_tp.layout {
        eprintln!("ormad: the scheduler probes stay off: {why}");
    }
    if let Err(why) = &k.futex_tp.layout {
        eprintln!("ormad: the futex probes stay off: {why}");
    }
    match mode {
        Mode::Serve { socket, group } => {
            let l = listen(&socket, &group)?;
            eprintln!("ormad: serving {}", socket.display());
            Daemon::new(k, Some(l)).run()
        }
        Mode::Text {
            pid,
            interval,
            libs,
        } => text::run(Daemon::new(k, None), pid, interval, &libs),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("ormad: {e}");
            ExitCode::FAILURE
        }
    }
}
