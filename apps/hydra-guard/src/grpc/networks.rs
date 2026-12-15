//! Discover choices inside Guard's network namespace, which can differ from Core's.
use hydra_wire::guard::CaptureNetwork;
use nix::net::if_::InterfaceFlags;
use std::net::Ipv4Addr;

pub(super) fn discover() -> Vec<CaptureNetwork> {
    let Ok(interfaces) = nix::ifaddrs::getifaddrs() else {
        return Vec::new();
    };
    choices(interfaces.filter_map(|row| {
        if !row.flags.contains(InterfaceFlags::IFF_UP)
            || row.flags.contains(InterfaceFlags::IFF_LOOPBACK)
        {
            return None;
        }
        let address = row.address?.as_sockaddr_in()?.ip();
        Some((row.interface_name, address.octets()))
    }))
}

pub(super) fn choices(
    rows: impl IntoIterator<Item = (impl AsRef<str>, [u8; 4])>,
) -> Vec<CaptureNetwork> {
    let mut pairs = std::collections::BTreeSet::new();
    for (name, bytes) in rows {
        let name = name.as_ref();
        let ip = Ipv4Addr::from(bytes);
        if name.is_empty()
            || name.len() > 15
            || name.contains(['/', ',', '*'])
            || name.chars().any(|c| c.is_whitespace() || c.is_control())
            || ip.is_loopback()
            || ip.is_unspecified()
            || ip.is_broadcast()
            || ip.is_multicast()
            || ip.is_link_local()
        {
            continue;
        }
        pairs.insert((name.to_owned(), ip));
        if pairs.len() == 128 {
            break;
        }
    }
    pairs
        .into_iter()
        .map(|(interface, ip)| CaptureNetwork {
            interface,
            address: ip.to_string(),
        })
        .collect()
}
