//! mDNS: this host announces `_orma._tcp` so that clients on the network list it.

use mdns_sd::{ServiceDaemon, ServiceInfo};

const SERVICE: &str = "_orma._tcp.local.";

pub fn announce(name: &str, port: u16) -> Result<ServiceDaemon, mdns_sd::Error> {
    let daemon = ServiceDaemon::new()?;
    let me = ServiceInfo::new(SERVICE, name, &format!("{name}.local."), (), port, None)?
        .enable_addr_auto();
    daemon.register(me)?;
    Ok(daemon)
}
