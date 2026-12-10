//! One TCP client to this user's orma-collectd: the bytes of both directions are copied as they
//! are, so a client on another host speaks the same protocol (design 12) as a local one.

use std::io;
use std::net::{Shutdown, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// How long a client waits for an orma-collectd this relay started.
const START_TIMEOUT: Duration = Duration::from_secs(5);

pub fn socket_path() -> io::Result<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "XDG_RUNTIME_DIR is not set"))?;
    Ok(PathBuf::from(dir).join("orma/collectd.sock"))
}

/// As `orma` does: the user unit when it is installed, else the binary on `PATH`, detached.
fn start_collectd() -> io::Result<()> {
    let unit = Command::new("systemctl")
        .args([
            "--user",
            "show",
            "-p",
            "LoadState",
            "--value",
            "orma-collectd.service",
        ])
        .output()
        .is_ok_and(|o| o.status.success() && o.stdout.trim_ascii() == b"loaded");
    let status = if unit {
        Command::new("systemctl")
            .args(["--user", "start", "orma-collectd.service"])
            .status()?
    } else {
        Command::new("setsid")
            .args(["-f", "orma-collectd"])
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?
    };
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "starting orma-collectd: {status}"
        )))
    }
}

/// The local connection, starting orma-collectd when nothing listens.
fn collectd(socket: &Path) -> io::Result<UnixStream> {
    match UnixStream::connect(socket) {
        Ok(s) => return Ok(s),
        Err(e)
            if !matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Err(e);
        }
        Err(_) => start_collectd()?,
    }
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        match UnixStream::connect(socket) {
            Ok(s) => return Ok(s),
            Err(e) if Instant::now() > deadline => return Err(e),
            Err(_) => thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// Copies until either side closes, then closes both.
pub fn serve(tcp: TcpStream, socket: &Path) -> io::Result<()> {
    tcp.set_nodelay(true)?;
    let unix = collectd(socket)?;
    let (mut tcp_in, mut unix_out) = (tcp.try_clone()?, unix.try_clone()?);
    let up = thread::spawn(move || {
        let _ = io::copy(&mut tcp_in, &mut unix_out);
        let _ = unix_out.shutdown(Shutdown::Both);
    });
    let (mut tcp_out, mut unix_in) = (tcp, unix);
    let _ = io::copy(&mut unix_in, &mut tcp_out);
    let _ = tcp_out.shutdown(Shutdown::Both);
    let _ = up.join();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use orma_proto::fake::server::FakeServer;
    use orma_proto::frame;
    use orma_proto::msg::{ClientOp, ClientRequest, Hello, PROTO, ServerMessage};
    use std::net::TcpListener;

    #[test]
    fn a_tcp_client_talks_to_collectd_through_the_relay() {
        let dir = std::env::temp_dir().join(format!("orma-relay-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("collectd.sock");
        let _ = std::fs::remove_file(&socket);
        let _server = FakeServer::start(&socket, Box::new(io::sink())).unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let relay_socket = socket.clone();
        thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            serve(tcp, &relay_socket).unwrap();
        });

        let mut client = TcpStream::connect(address).unwrap();
        let hello = Hello {
            proto: PROTO,
            client: "test".into(),
            pid: 1,
        };
        frame::write_json(
            &mut client,
            &ClientRequest {
                id: 1,
                op: ClientOp::Hello(hello),
            },
        )
        .unwrap();
        let reply = frame::read(&mut client).unwrap().expect("a frame");
        let message: ServerMessage = serde_json::from_slice(&reply.payload).unwrap();
        assert!(matches!(message, ServerMessage::Hello(_)), "{message:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
