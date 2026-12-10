//! orma-relay: this user's orma-collectd on the network. Each TCP connection is relayed to the
//! collectd socket unchanged, and the host is announced with mDNS (design 23). There is no
//! authentication: it is meant for a vehicle's own network.

mod peers;
mod relay;

use std::net::TcpListener;
use std::process::ExitCode;
use std::sync::Arc;
use std::thread;

const PORT: u16 = 7470;
const USAGE: &str = "usage: orma-relay [--name NAME] [--port N] [--no-mdns]";

struct Args {
    port: u16,
    mdns: bool,
    /// The name announced; the host name by default.
    name: Option<String>,
}

fn args() -> Result<Args, String> {
    let mut a = Args {
        port: PORT,
        mdns: true,
        name: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = || it.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--port" => a.port = value()?.parse().map_err(|e| format!("--port: {e}"))?,
            "--name" => a.name = Some(value()?),
            "--no-mdns" => a.mdns = false,
            "-h" | "--help" => return Err(String::new()),
            _ => return Err(format!("unknown argument {arg}")),
        }
    }
    Ok(a)
}

fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map_or_else(|_| "unknown".into(), |s| s.trim().to_string())
}

fn main() -> ExitCode {
    let a = match args() {
        Ok(a) => a,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("orma-relay: {e}");
            }
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let socket = match relay::socket_path() {
        Ok(s) => Arc::new(s),
        Err(e) => {
            eprintln!("orma-relay: {e}");
            return ExitCode::FAILURE;
        }
    };
    let listener = match TcpListener::bind(("0.0.0.0", a.port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("orma-relay: port {}: {e}", a.port);
            return ExitCode::FAILURE;
        }
    };
    let name = a.name.unwrap_or_else(hostname);
    // Kept: dropping the daemon ends the announcement.
    let _mdns = if a.mdns {
        match peers::announce(&name, a.port) {
            Ok(d) => Some(d),
            Err(e) => {
                eprintln!("orma-relay: mDNS: {e}; clients connect by address");
                None
            }
        }
    } else {
        None
    };
    eprintln!("orma-relay: {name} on port {}", a.port);
    for stream in listener.incoming() {
        let Ok(tcp) = stream else { continue };
        let socket = Arc::clone(&socket);
        thread::spawn(move || {
            let peer = tcp.peer_addr().map(|p| p.to_string()).unwrap_or_default();
            if let Err(e) = relay::serve(tcp, &socket) {
                eprintln!("orma-relay: {peer}: {e}");
            }
        });
    }
    ExitCode::SUCCESS
}
