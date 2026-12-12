//! This machine's LAN address, so the host can tell friends what to type.

use std::net::{IpAddr, Ipv4Addr, UdpSocket};

/// This machine's IPv4 address on the default route, without sending a packet.
///
/// `connect` on a UDP socket only picks the route; `local_addr` then reads the
/// address the kernel chose. `None` when the machine has no route (offline).
pub fn lan_ipv4() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(8, 8, 8, 8), 80)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() => Some(ip),
        _ => None,
    }
}

/// The address friends type: `ws://192.168.1.5:7878/ws`, or `localhost` when unknown.
pub fn host_url(ip: Option<Ipv4Addr>, port: u16) -> String {
    match ip {
        Some(ip) => format!("ws://{ip}:{port}/ws"),
        None => format!("ws://localhost:{port}/ws"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_host_url_uses_the_lan_address() {
        let ip = Ipv4Addr::new(192, 168, 1, 5);
        assert_eq!(host_url(Some(ip), 7878), "ws://192.168.1.5:7878/ws");
    }

    #[test]
    fn without_an_address_it_falls_back_to_localhost() {
        assert_eq!(host_url(None, 7878), "ws://localhost:7878/ws");
    }
}
