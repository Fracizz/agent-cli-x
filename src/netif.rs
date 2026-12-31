//! Rank local IPv4 addresses for pairing invitations.
//! The default route may use a VPN or proxy tunnel that the caller cannot reach.
//! Consider adapter names and types as well as the route.

use std::net::Ipv4Addr;

/// 一块网卡上的一个 IPv4 地址。
#[derive(Debug, Clone)]
pub struct Iface {
    pub name: String,
    pub ip: Ipv4Addr,
    /// 有默认网关（真实接入局域网的网卡通常有）
    pub gateway: bool,
    /// 系统接口类型、网卡描述或地址前缀表明它可能是隧道。
    pub tunnel: bool,
    /// Windows 上网卡名称可能很普通，只有驱动描述能识别代理。
    proxy: bool,
}

/// VPN / 代理 / 容器 / 虚拟机内部网卡的常见名称片段（小写比较）。
const VIRTUAL_HINTS: &[&str] = &[
    "tun",
    "tap",
    "wintun",
    "wireguard",
    "wg",
    "vpn",
    "tailscale",
    "zerotier",
    "zt",
    "trustagent",
];

// 代理的本地入口不适合分享。通用 TUN、WireGuard 等仍可能是可达的组网地址。
const PROXY_HINTS: &[&str] = &["singbox", "sing-box", "clash", "mihomo", "v2ray", "xray"];

fn proxy_adapter(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    PROXY_HINTS.iter().any(|hint| lower.contains(hint))
}

const INTERNAL_HINTS: &[&str] = &[
    "docker",
    "br-",
    "virbr",
    "vmnet",
    "default switch",
    "wsl",
    "loopback",
];

// Linux veth 与 Windows vEthernet 前缀相同。Hyper-V 外部交换机可能承载唯一的局域网地址。
fn internal_adapter(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    (n.starts_with("veth") && !n.starts_with("vethernet"))
        || INTERNAL_HINTS.iter().any(|h| n.contains(h))
}

fn looks_virtual(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    internal_adapter(name)
        || proxy_adapter(name)
        || VIRTUAL_HINTS.iter().any(|h| {
            // 短片段（wg / zt / tun / tap）只匹配名称开头或独立单词，避免误伤 "Ethernet 2" 之类
            if h.len() <= 3 {
                n.starts_with(h)
                    || n.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| {
                        w.starts_with(h) && w[h.len()..].chars().all(|c| c.is_ascii_digit())
                    })
                    || n.ends_with(&format!("_{h}"))
            } else {
                n.contains(h)
            }
        })
}

// VPN 驱动可能报告普通以太网类型和本地化的通用名称。/32 只降权，保留专线/VPN 配对机会。
#[cfg(any(windows, test))]
fn windows_tunnel(if_type: u32, description: &str, prefix: u8) -> bool {
    // PPP、专有虚拟网卡和隧道。
    matches!(if_type, 23 | 53 | 131) || prefix == 32 || looks_virtual(description)
}

fn fake_ip(ip: Ipv4Addr) -> bool {
    matches!(ip.octets(), [198, 18 | 19, _, _])
}

/// 分数越高越可能被其他机器访问到；负数表示不应作为首选。
fn score(i: &Iface) -> i32 {
    let o = i.ip.octets();
    if i.ip.is_loopback() || i.ip.is_link_local() || i.ip.is_unspecified() {
        return -100;
    }
    let mut s = 0;
    if i.gateway {
        s += 40;
    }
    if i.tunnel || looks_virtual(&i.name) {
        s -= 60;
    }
    // 198.18.0.0/15：常见代理 fake-ip 网段
    if fake_ip(i.ip) {
        s -= 60;
    }
    if i.ip.is_private() {
        s += 10;
        if o[0] == 192 && o[1] == 168 {
            s += 3;
        } else if o[0] == 10 {
            s += 2;
        }
    }
    s
}

/// 按优先级排好的可用地址（已去掉回环、链路本地地址）；`route` 为系统选路给出的地址，同分时优先。
pub fn ranked(mut list: Vec<Iface>, route: Option<Ipv4Addr>) -> Vec<Iface> {
    list.retain(|i| score(i) > -100);
    list.sort_by_key(|i| {
        let bonus = i32::from(Some(i.ip) == route);
        -(score(i) * 2 + bonus)
    });
    let mut seen = std::collections::HashSet::new();
    list.retain(|i| seen.insert(i.ip));
    list
}

/// 系统路由选出的出口地址（UDP connect 不发包）。
fn route_ip() -> Option<Ipv4Addr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("8.8.8.8:80").ok()?;
    match s.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(v) if !v.is_unspecified() && !v.is_loopback() => Some(v),
        _ => None,
    }
}

pub const MAX_FALLBACKS: usize = 3;

/// Hub 沿用原来的上报范围。只有主动发出的对端邀请可以附带低优先级的 VPN 地址。
pub fn pair_ips() -> (Option<String>, Vec<String>) {
    candidates(list(), route_ip(), false)
}

/// 旧邀请可能包含本机也拥有的代理地址。这里必须查看原始网卡，不能用过滤后的邀请列表。
pub fn local_ipv4s() -> Vec<Ipv4Addr> {
    list().into_iter().map(|i| i.ip).collect()
}

pub fn peer_ips() -> (Option<String>, Vec<String>) {
    candidates(list(), route_ip(), true)
}

fn candidates(
    list: Vec<Iface>,
    route: Option<Ipv4Addr>,
    invite: bool,
) -> (Option<String>, Vec<String>) {
    let mut list = ranked(list, route);
    if invite {
        list.retain(|i| !i.proxy && !internal_adapter(&i.name) && !fake_ip(i.ip));
    }
    let Some((first, rest)) = list.split_first() else {
        return (
            // 枚举失败时也无法判断出口是否为代理，不能将它直接写进邀请。
            route.filter(|_| !invite).map(|r| r.to_string()),
            Vec::new(),
        );
    };
    let others = rest
        .iter()
        .filter(|i| invite || score(i) >= 0)
        .take(if invite { MAX_FALLBACKS } else { usize::MAX })
        .map(|i| i.ip.to_string())
        .collect();
    (Some(first.ip.to_string()), others)
}

#[cfg(windows)]
fn list() -> Vec<Iface> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST,
        GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    const IF_OPER_STATUS_UP: i32 = 1;

    let flags = GAA_FLAG_INCLUDE_GATEWAYS
        | GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size: u32 = 32 * 1024;
    let mut buf: Vec<u64> = Vec::new();
    for _ in 0..3 {
        buf = vec![0u64; (size as usize).div_ceil(8)];
        // SAFETY: 缓冲区按 8 字节对齐、长度为 size 字节；系统在其中写入链表。
        let rc = unsafe {
            GetAdaptersAddresses(
                AF_INET as u32,
                flags,
                std::ptr::null(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        match rc {
            0 => break,
            111 => continue, // ERROR_BUFFER_OVERFLOW：size 已更新为所需大小
            _ => return Vec::new(),
        }
    }
    let mut out = Vec::new();
    let mut p = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    // SAFETY: 遍历系统返回的链表，所有指针都指向 buf 内部或为空。
    unsafe {
        while !p.is_null() {
            let a = &*p;
            p = a.Next;
            if a.OperStatus != IF_OPER_STATUS_UP {
                continue;
            }
            let name = wide_to_string(a.FriendlyName);
            let description = wide_to_string(a.Description);
            let proxy = proxy_adapter(&name) || proxy_adapter(&description);
            // VPN 常附带 0.0.0.0 占位网关，不能仅凭链表非空给它加分。
            let mut gateway = false;
            let mut g = a.FirstGatewayAddress;
            while !g.is_null() {
                let sa = (*g).Address.lpSockaddr;
                if !sa.is_null()
                    && (*sa).sa_family == AF_INET
                    && (*(sa as *const SOCKADDR_IN)).sin_addr.S_un.S_addr != 0
                {
                    gateway = true;
                    break;
                }
                g = (*g).Next;
            }
            let mut u = a.FirstUnicastAddress;
            while !u.is_null() {
                let ua = &*u;
                u = ua.Next;
                let sa = ua.Address.lpSockaddr;
                if sa.is_null() || (*sa).sa_family != AF_INET {
                    continue;
                }
                let sin = &*(sa as *const SOCKADDR_IN);
                let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.S_un.S_addr));
                out.push(Iface {
                    name: name.clone(),
                    proxy,
                    ip,
                    gateway,
                    tunnel: windows_tunnel(a.IfType, &description, ua.OnLinkPrefixLength),
                });
            }
        }
    }
    out
}

#[cfg(windows)]
unsafe fn wide_to_string(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut n = 0;
    while *p.add(n) != 0 {
        n += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
}

#[cfg(unix)]
fn list() -> Vec<Iface> {
    // /proc/net/route 中目标为 0 的行即默认路由所在网卡（非 Linux 读不到，按无网关处理）
    let gw_ifaces: Vec<String> = std::fs::read_to_string("/proc/net/route")
        .unwrap_or_default()
        .lines()
        .skip(1)
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let name = f.next()?;
            (f.next()? == "00000000").then(|| name.to_string())
        })
        .collect();
    let mut out = Vec::new();
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs 成功后遍历链表，最后 freeifaddrs 释放。
    unsafe {
        if libc::getifaddrs(&mut head) != 0 {
            return out;
        }
        let mut p = head;
        while !p.is_null() {
            let a = &*p;
            p = a.ifa_next;
            let up = a.ifa_flags & (libc::IFF_UP as u32) != 0;
            if !up || a.ifa_addr.is_null() || i32::from((*a.ifa_addr).sa_family) != libc::AF_INET {
                continue;
            }
            let sin = &*(a.ifa_addr as *const libc::sockaddr_in);
            let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
            let name = std::ffi::CStr::from_ptr(a.ifa_name)
                .to_string_lossy()
                .to_string();
            out.push(Iface {
                gateway: gw_ifaces.contains(&name),
                proxy: proxy_adapter(&name),
                tunnel: a.ifa_flags & (libc::IFF_POINTOPOINT as u32) != 0,
                name,
                ip,
            });
        }
        libc::freeifaddrs(head);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn i(name: &str, ip: &str, gateway: bool, tunnel: bool) -> Iface {
        Iface {
            name: name.into(),
            proxy: proxy_adapter(name),
            ip: ip.parse().unwrap(),
            gateway,
            tunnel,
        }
    }

    #[test]
    fn windows_lan_beats_vpn_even_when_vpn_owns_default_route() {
        assert!(!looks_virtual("vEthernet (外部网络)"));
        assert!(looks_virtual("veth12ab"));
        assert!(looks_virtual("vEthernet (Default Switch)"));
        assert!(windows_tunnel(6, "Example VPN Virtual NIC", 24));
        assert!(windows_tunnel(6, "TrustAgent VNIC", 24));
        assert!(windows_tunnel(6, "Ethernet", 32));
        assert!(!windows_tunnel(
            6,
            "Hyper-V Virtual Ethernet Adapter #3",
            24
        ));
        let list = vec![
            i(
                "以太网 2",
                "172.16.5.40",
                false,
                windows_tunnel(6, "Virtual NIC", 32),
            ),
            i(
                "以太网 3",
                "192.168.60.30",
                true,
                windows_tunnel(6, "Example VPN Virtual NIC", 32),
            ),
            i("vEthernet (外部网络)", "192.168.50.20", true, false),
            i("vEthernet (Default Switch)", "172.20.0.1", false, false),
        ];
        let route = Some("192.168.60.30".parse().unwrap());
        let (best, others) = candidates(list.clone(), route, true);
        assert_eq!(best.as_deref(), Some("192.168.50.20"));
        assert_eq!(others, ["192.168.60.30", "172.16.5.40"]);
        assert!(candidates(list.clone(), route, false).1.is_empty());
        assert_eq!(
            candidates(list[..2].to_vec(), route, true).0.as_deref(),
            Some("192.168.60.30")
        );
    }

    #[test]
    fn invitation_candidates_are_distinct_bounded_and_routable() {
        let mut list = vec![
            i("vethabc", "172.17.0.1", true, false),
            i("singbox_tun", "198.18.0.1", true, true),
            i("vEthernet (WSL)", "172.22.0.1", false, false),
        ];
        assert_eq!(
            candidates(list.clone(), Some(list[0].ip), true),
            (None, vec![])
        );
        for ip in [
            "10.0.0.1", "10.0.0.2", "10.0.0.1", "10.0.0.3", "10.0.0.4", "10.0.0.5",
        ] {
            list.push(i("eth0", ip, true, false));
        }
        let (best, others) = candidates(list, None, true);
        assert_eq!(best.as_deref(), Some("10.0.0.1"));
        assert_eq!(others, ["10.0.0.2", "10.0.0.3", "10.0.0.4"]);
    }

    #[test]
    fn invitations_exclude_proxy_adapters_even_when_they_own_the_route() {
        let proxies = vec![
            i("singbox_tun", "172.18.0.1", true, true),
            i("Clash Adapter", "10.1.0.1", true, true),
            i("Mihomo", "10.2.0.1", true, true),
        ];
        let route = Some(proxies[0].ip);
        assert_eq!(candidates(vec![], route, true), (None, vec![]));
        assert_eq!(candidates(proxies.clone(), route, true), (None, vec![]));
        assert!(candidates(proxies.clone(), route, false).0.is_some());
        let mut list = proxies;
        list.extend([
            i("vEthernet (外部网络)", "192.168.10.93", true, false),
            i("wg0", "10.9.0.1", false, true),
            i("Tailscale", "100.64.0.2", false, true),
        ]);
        let (best, others) = candidates(list, route, true);
        assert_eq!(best.as_deref(), Some("192.168.10.93"));
        assert_eq!(others, ["10.9.0.1", "100.64.0.2"]);
        // 同一网段也可能是真实的局域网，不能按地址封禁。
        assert_eq!(
            candidates(vec![i("eth0", "172.18.0.1", true, false)], route, true).0,
            Some("172.18.0.1".into())
        );
    }

    #[test]
    fn tun_route_is_not_preferred() {
        // The proxy owns the default route, but the LAN uses an external Hyper-V switch.
        let list = vec![
            i("singbox_tun", "172.18.0.1", true, true),
            i("vEthernet (VM-Bridge)", "192.168.10.87", true, false),
            i("vEthernet (Default Switch)", "172.20.64.1", false, false),
            i(
                "vEthernet (WSL (Hyper-V firewall))",
                "172.23.128.1",
                false,
                false,
            ),
        ];
        let r = ranked(list, Some("172.18.0.1".parse().unwrap()));
        assert_eq!(r[0].ip.to_string(), "192.168.10.87");
    }

    #[test]
    fn route_wins_on_tie_and_names() {
        let list = vec![
            i("eth0", "10.0.0.5", true, false),
            i("eth1", "10.0.1.5", true, false),
        ];
        let r = ranked(list, Some("10.0.1.5".parse().unwrap()));
        assert_eq!(r[0].ip.to_string(), "10.0.1.5");
        assert!(looks_virtual("tun0") && looks_virtual("wg0") && looks_virtual("Clash"));
        assert!(looks_virtual("docker0") && looks_virtual("singbox_tun"));
        assert!(!looks_virtual("Ethernet 2") && !looks_virtual("eth0"));
        assert!(!looks_virtual("以太网") && !looks_virtual("Wi-Fi") && !looks_virtual("enp3s0"));
    }

    #[test]
    fn loopback_and_link_local_dropped() {
        let list = vec![
            i("lo", "127.0.0.1", false, false),
            i("eth0", "169.254.3.4", false, false),
        ];
        assert!(ranked(list, None).is_empty());
    }
}
