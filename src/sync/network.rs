//! Where this computer can be found on its networks. It can have several
//! adapters at once: a cable, Wi-Fi, a VPN, virtual machines. Which of them
//! the other device is behind can't be told from here, so a code has all of
//! them, the likely ones first, and the page tries them together.
use super::browsers::PORT;
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket},
    sync::{atomic::{AtomicBool, Ordering::Relaxed}, Mutex},
    thread,
    time::{Duration, Instant},
};

/// How likely another device is behind an adapter.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Kind {
    Usual,
    Vpn,
    /// Between this computer and virtual machines in it.
    Virtual,
}
/// With so many, a code still fits its square.
const MOST_V4: usize = 4;
const MOST_V6: usize = 2;

/// Every address that other devices may reach this computer at, the likely
/// ones first.
pub fn addresses() -> Vec<IpAddr> {
    pick(adapters(), way_out())
}
fn pick(mut all: Vec<(Kind, IpAddr)>, usual: Option<IpAddr>) -> Vec<IpAddr> {
    // The one that leads out is known even where the adapters can't be read.
    if let Some(at) = usual.filter(|at| all.iter().all(|a| a.1 != *at)) {
        all.push((Kind::Usual, at));
    }
    all.retain(|(_, at)| match at {
        IpAddr::V4(at) => !at.is_loopback() && !at.is_link_local() && !at.is_unspecified(),
        // A browser can't use one that needs the name of an adapter with it.
        IpAddr::V6(at) => local(at) || at.segments()[0] & 0xe000 == 0x2000,
    });
    // Among IPv6 ones, those of the network itself stay when the provider
    // gives out others.
    all.sort_by_key(|(kind, at)| (at.is_ipv6(), *kind, Some(*at) != usual, matches!(at, IpAddr::V6(a) if !local(a))));
    let mut out: Vec<IpAddr> = vec![];
    for (_, at) in all {
        let most = if at.is_ipv6() { MOST_V6 } else { MOST_V4 };
        if !out.contains(&at) && out.iter().filter(|o| o.is_ipv6() == at.is_ipv6()).count() < most {
            out.push(at);
        }
    }
    out
}
/// fc00::/7, the private addresses of IPv6.
fn local(at: &Ipv6Addr) -> bool {
    at.segments()[0] & 0xfe00 == 0xfc00
}
/// The address that is used for what leaves the network. Nothing is sent: it
/// asks which one would be.
fn way_out() -> Option<IpAddr> {
    let probe = UdpSocket::bind("0.0.0.0:0").ok()?;
    probe.connect("192.0.2.1:9").ok()?;
    probe.local_addr().ok().map(|a| a.ip())
}
/// Whether a caller is on a network of this computer, and not on the
/// internet: that can reach IPv6 addresses, and IPv4 ones where a computer has
/// no router before it or that lets everyone through. 100.64/10 is what some
/// VPNs give out.
pub fn neighbor(at: IpAddr) -> bool {
    let own = || adapters().into_iter().map(|a| a.1);
    match at {
        _ if at.is_loopback() => true,
        IpAddr::V4(at) => at.is_private() || at.is_link_local() || at.octets()[0] == 100 && at.octets()[1] & 0xc0 == 64 || own().any(|a| matches!(a, IpAddr::V4(a) if a.octets()[..3] == at.octets()[..3])),
        IpAddr::V6(at) => local(&at) || own().any(|a| matches!(a, IpAddr::V6(a) if a.segments()[..4] == at.segments()[..4])),
    }
}

/// What a page is told: the addresses as it writes them, and this computer's
/// name, which stays when the router gives out other addresses. Without
/// `wait` the name can come a moment later.
pub fn places(wait: bool) -> Vec<String> {
    static NAME: Mutex<Option<(Vec<IpAddr>, Instant, Option<String>)>> = Mutex::new(None);
    static ASKING: AtomicBool = AtomicBool::new(false);
    let all = addresses();
    if all.is_empty() {
        return vec![];
    }
    // Someone else may be asking for the name just now.
    for _ in 0..40 {
        if !wait || !ASKING.load(Relaxed) {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let known = NAME.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let fresh = known.as_ref().is_some_and(|(of, at, _)| *of == all && at.elapsed() < Duration::from_secs(600));
    let mut name = known.and_then(|k| k.2);
    if !fresh && !ASKING.swap(true, Relaxed) {
        let of = all.clone();
        let ask = move || {
            let name = name_for(&of);
            *NAME.lock().unwrap_or_else(|e| e.into_inner()) = Some((of, Instant::now(), name.clone()));
            ASKING.store(false, Relaxed);
            name
        };
        if wait {
            name = ask();
        } else if thread::Builder::new().spawn(ask).is_err() {
            ASKING.store(false, Relaxed);
        }
    }
    all.iter().map(|at| match at { IpAddr::V4(at) => at.to_string(), IpAddr::V6(at) => format!("[{at}]") }).chain(name).collect()
}
/// The name with ".local" if that leads here. If this computer can't tell,
/// the bare one: many routers know it, and other Windows computers ask for it.
fn name_for(addresses: &[IpAddr]) -> Option<String> {
    let name = host()?.split('.').next()?.to_ascii_lowercase();
    if name.is_empty() || name.len() > 63 || name == "localhost" || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') || name.starts_with('-') {
        return None;
    }
    let long = format!("{name}.local");
    // Asking can take long where nothing knows such names.
    let (tell, told) = std::sync::mpsc::channel();
    let ask = long.clone();
    let _ = thread::Builder::new().spawn(move || {
        let _ = tell.send((ask, PORT).to_socket_addrs().map(|a| a.collect::<Vec<SocketAddr>>()));
    });
    let leads_here = told.recv_timeout(Duration::from_millis(1500)).ok().and_then(Result::ok).is_some_and(|found| found.iter().any(|a| addresses.contains(&a.ip())));
    Some(if leads_here { long } else { name })
}

#[cfg(windows)]
fn host() -> Option<String> {
    std::env::var("COMPUTERNAME").ok()
}
#[cfg(unix)]
fn host() -> Option<String> {
    let mut data = [0u8; 256];
    // SAFETY: it writes no more than it is given.
    if unsafe { libc::gethostname(data.as_mut_ptr().cast(), 255) } != 0 {
        return None;
    }
    String::from_utf8(data.split(|&b| b == 0).next()?.to_vec()).ok()
}

/// What an adapter is, by what it calls itself. None for networks of
/// containers, which lead to no other device.
#[cfg(any(unix, test))]
fn kind_of(name: &str) -> Option<Kind> {
    const INSIDE: [&str; 9] = ["docker", "br-", "veth", "lxc", "podman", "cni", "flannel", "cali", "lo"];
    const VPN: [&str; 10] = ["tun", "tap", "wg", "ppp", "utun", "ipsec", "tailscale", "zt", "nordlynx", "proton"];
    const VIRTUAL: [&str; 5] = ["virbr", "vmnet", "vboxnet", "vnet", "bridge1"];
    let is = |all: &[&str]| all.iter().any(|n| name.starts_with(n));
    if is(&INSIDE) { None } else if is(&VPN) { Some(Kind::Vpn) } else if is(&VIRTUAL) { Some(Kind::Virtual) } else { Some(Kind::Usual) }
}
#[cfg(unix)]
fn adapters() -> Vec<(Kind, IpAddr)> {
    let mut all = vec![];
    let passing = passing();
    let mut list = std::ptr::null_mut();
    // SAFETY: the list is only read, up to its end, before it is given back.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return all;
        }
        let mut next = list;
        while let Some(one) = next.as_ref() {
            next = one.ifa_next;
            let Some(kind) = kind_of(&std::ffi::CStr::from_ptr(one.ifa_name).to_string_lossy()) else { continue };
            let Some(family) = one.ifa_addr.as_ref().map(|a| a.sa_family as i32) else { continue };
            if one.ifa_flags & libc::IFF_UP as u32 == 0 || one.ifa_flags & libc::IFF_RUNNING as u32 == 0 {
                continue;
            }
            if family == libc::AF_INET {
                let at = one.ifa_addr.cast::<libc::sockaddr_in>().read_unaligned();
                all.push((kind, Ipv4Addr::from(u32::from_be(at.sin_addr.s_addr)).into()));
            } else if family == libc::AF_INET6 {
                let at = Ipv6Addr::from(one.ifa_addr.cast::<libc::sockaddr_in6>().read_unaligned().sin6_addr.s6_addr);
                if !passing.contains(&at) {
                    all.push((kind, at.into()));
                }
            }
        }
        libc::freeifaddrs(list);
    }
    all
}
/// IPv6 addresses that change every day, or that can't be used now or for
/// long. Only Linux tells here.
#[cfg(unix)]
fn passing() -> Vec<Ipv6Addr> {
    let text = std::fs::read_to_string("/proc/net/if_inet6").unwrap_or_default();
    text.lines().filter_map(|line| {
        let mut parts = line.split_whitespace();
        let at = u128::from_str_radix(parts.next()?, 16).ok()?;
        // Temporary, failed, deprecated and tentative.
        (u32::from_str_radix(parts.nth(3)?, 16).ok()? & (0x01 | 0x08 | 0x20 | 0x40) != 0).then(|| at.into())
    }).collect()
}
#[cfg(windows)]
fn adapters() -> Vec<(Kind, IpAddr)> {
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};
    // One after the other: without IPv6, asking for both gives nothing.
    [AF_INET, AF_INET6].into_iter().flat_map(|family| adapters_of(family as u32)).collect()
}
#[cfg(windows)]
fn adapters_of(family: u32) -> Vec<(Kind, IpAddr)> {
    use windows_sys::Win32::{NetworkManagement::{IpHelper::*, Ndis::IfOperStatusUp}, Networking::WinSock::*};
    const VPN: [&str; 10] = ["vpn", "tap-", "wintun", "wireguard", "tailscale", "zerotier", "tunnel", "anyconnect", "fortinet", "globalprotect"];
    let mut all = vec![];
    let mut size = 32u32 << 10;
    // In pieces of 8 bytes, since what comes needs to lie at such places.
    let mut room: Vec<u64> = vec![];
    // SAFETY: it writes no more than there is room for, and says when that
    // isn't enough. The list lies in there and is only read.
    unsafe {
        let mut done = 1;
        for _ in 0..4 {
            room = vec![0; size as usize / 8 + 1];
            done = GetAdaptersAddresses(family, GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER | GAA_FLAG_INCLUDE_GATEWAYS, std::ptr::null(), room.as_mut_ptr().cast(), &mut size);
            // ERROR_BUFFER_OVERFLOW
            if done != 111 {
                break;
            }
        }
        if done != 0 {
            return all;
        }
        let mut next: *const IP_ADAPTER_ADDRESSES_LH = room.as_ptr().cast();
        while let Some(one) = next.as_ref() {
            next = one.Next;
            // 24 is the computer itself.
            if one.OperStatus != IfOperStatusUp || one.IfType == 24 {
                continue;
            }
            let text = |p: *const u16| if p.is_null() { String::new() } else { String::from_utf16_lossy(std::slice::from_raw_parts(p, (0..).take_while(|&i| *p.add(i) != 0).count())) };
            let about = format!("{} {}", text(one.Description), text(one.FriendlyName)).to_lowercase();
            let kind = if [IF_TYPE_PPP, IF_TYPE_TUNNEL, IF_TYPE_PROP_VIRTUAL].contains(&one.IfType) || VPN.iter().any(|v| about.contains(v)) {
                Kind::Vpn
            } else if one.FirstGatewayAddress.is_null() && ["virtual", "vmware", "hyper-v", "vethernet"].iter().any(|v| about.contains(v)) {
                // With a way out, it is what Hyper-V puts in front of the
                // computer's own adapter.
                Kind::Virtual
            } else {
                Kind::Usual
            };
            let mut place = one.FirstUnicastAddress as *const IP_ADAPTER_UNICAST_ADDRESS_LH;
            while let Some(a) = place.as_ref() {
                place = a.Next;
                let Some(family) = a.Address.lpSockaddr.as_ref().map(|s| s.sa_family) else { continue };
                if family == AF_INET {
                    let at = a.Address.lpSockaddr.cast::<SOCKADDR_IN>().read_unaligned();
                    all.push((kind, Ipv4Addr::from(u32::from_be(at.sin_addr.S_un.S_addr)).into()));
                } else if family == AF_INET6 && a.SuffixOrigin != IpSuffixOriginRandom && a.DadState == IpDadStatePreferred {
                    // Random ones change every day.
                    let at = a.Address.lpSockaddr.cast::<SOCKADDR_IN6>().read_unaligned();
                    all.push((kind, Ipv6Addr::from(at.sin6_addr.u.Byte).into()));
                }
            }
        }
    }
    all
}
