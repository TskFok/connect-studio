use nix::{ifaddrs::getifaddrs, net::if_::InterfaceFlags};
use rand_core::{OsRng, RngCore};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddrV6, UdpSocket};

/// 按 Apple TN3179 触发本地网络权限检查。UDP connect 不发送数据，
/// 是否弹窗由系统决定；离线、拒绝或无可用接口都不影响启动。
pub(super) fn request_access() {
    for interface in getifaddrs().into_iter().flatten() {
        if !interface
            .flags
            .contains(InterfaceFlags::IFF_UP | InterfaceFlags::IFF_BROADCAST)
        {
            continue;
        }
        let Some(addr) = interface.address.as_ref().and_then(|a| a.as_sockaddr_in6()) else {
            continue;
        };
        let mut host = [0; 8];
        if OsRng.try_fill_bytes(&mut host).is_err() {
            continue;
        }
        let Some(target) = probe_address(addr.ip(), addr.scope_id(), host) else {
            continue;
        };
        if UdpSocket::bind((Ipv6Addr::UNSPECIFIED, 0))
            .and_then(|socket| socket.connect(target))
            .is_ok()
        {
            return;
        }
    }

    // IPv6 不可用时尝试本地链路组播地址，不依赖已保存的服务器。
    if let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) {
        let _ = socket.connect((Ipv4Addr::new(224, 0, 0, 1), 9));
    }
}

fn probe_address(ip: Ipv6Addr, scope: u32, host: [u8; 8]) -> Option<SocketAddrV6> {
    if !ip.is_unicast_link_local() || scope == 0 {
        return None;
    }
    let mut bytes = ip.octets();
    bytes[8..].copy_from_slice(&host);
    Some(SocketAddrV6::new(bytes.into(), 9, 0, scope))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_replaces_the_host_part_and_preserves_the_link_scope() {
        let ip = "fe80::1234".parse().unwrap();
        let addr = probe_address(ip, 7, [0, 0, 0, 0, 0, 0, 0xab, 0xcd]).unwrap();
        assert_eq!(*addr.ip(), "fe80::abcd".parse::<Ipv6Addr>().unwrap());
        assert_eq!(addr.scope_id(), 7);
        assert_eq!(addr.port(), 9);
    }

    #[test]
    fn skips_loopback_global_and_unscoped_addresses() {
        for ip in ["::1", "2001:db8::1", "fd00::1"] {
            assert!(probe_address(ip.parse().unwrap(), 7, [1; 8]).is_none());
        }
        assert!(probe_address("fe80::1".parse().unwrap(), 0, [1; 8]).is_none());
    }
}
