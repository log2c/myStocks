//! 网卡枚举和连接前接口绑定。显式选定接口的任何失败必须向上传播。
use crate::{Error, Result};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// Windows 的 name 为 FriendlyName，与旧版 Go net.Interface.Name 一致；
/// stable_id 为不可变 adapter GUID。macOS 二者均为 en0/utunN 等系统接口名。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkInterface {
    pub name: String,
    pub stable_id: String,
    pub index: u32,
    pub ipv6_index: u32,
    pub addresses: Vec<IpAddr>,
    pub is_up: bool,
    pub is_loopback: bool,
}

impl NetworkInterface {
    pub fn ipv4_address(&self) -> Option<Ipv4Addr> {
        self.addresses.iter().find_map(|ip| match ip {
            IpAddr::V4(ip) if !ip.is_unspecified() => Some(*ip),
            _ => None,
        })
    }

    pub fn ipv6_address(&self) -> Option<Ipv6Addr> {
        self.addresses.iter().find_map(|ip| match ip {
            IpAddr::V6(ip) if !ip.is_unspecified() => Some(*ip),
            _ => None,
        })
    }

    pub fn label(&self) -> String {
        let addresses = self
            .addresses
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        if addresses.is_empty() {
            self.name.clone()
        } else {
            format!("{} · {}", self.name, addresses)
        }
    }

    /// 为 HTTP 客户端提供明确的本地地址；没有选定地址族时绝不返回 unspecified。
    pub fn local_address(&self, ipv6: bool) -> Result<IpAddr> {
        self.binding_index(ipv6)?;
        if ipv6 {
            self.ipv6_address().map(IpAddr::V6)
        } else {
            self.ipv4_address().map(IpAddr::V4)
        }
        .ok_or_else(|| self.family_error(ipv6))
    }

    fn family_error(&self, ipv6: bool) -> Error {
        Error::InterfaceAddressFamily {
            interface: self.name.clone(),
            family: if ipv6 { "IPv6" } else { "IPv4" },
        }
    }

    pub(crate) fn binding_index(&self, ipv6: bool) -> Result<u32> {
        if !self.is_up {
            return Err(Error::InterfaceDown(self.name.clone()));
        }
        let index = if ipv6 { self.ipv6_index } else { self.index };
        let has_address = if ipv6 {
            self.ipv6_address().is_some()
        } else {
            self.ipv4_address().is_some()
        };
        if index == 0 || !has_address {
            return Err(self.family_error(ipv6));
        }
        Ok(index)
    }
}

pub fn interfaces() -> Result<Vec<NetworkInterface>> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let entries =
            if_addrs::get_if_addrs().map_err(|e| Error::io("enumerate network interfaces", e))?;
        let mut grouped: BTreeMap<String, NetworkInterface> = BTreeMap::new();
        for entry in entries {
            let ip = entry.ip();
            let up = entry.is_oper_up();
            #[cfg(target_os = "windows")]
            let stable_id = entry.adapter_name.clone();
            #[cfg(target_os = "macos")]
            let stable_id = entry.name.clone();
            let iface = grouped
                .entry(stable_id.clone())
                .or_insert_with(|| NetworkInterface {
                    name: entry.name.clone(),
                    stable_id,
                    index: 0,
                    ipv6_index: 0,
                    addresses: Vec::new(),
                    is_up: up,
                    is_loopback: ip.is_loopback(),
                });
            iface.is_up |= up;
            iface.is_loopback &= ip.is_loopback();
            if !iface.addresses.contains(&ip) {
                iface.addresses.push(ip);
            }
            if let Some(index) = entry.index {
                if ip.is_ipv6() {
                    iface.ipv6_index = index;
                } else {
                    iface.index = index;
                }
                #[cfg(target_os = "macos")]
                {
                    iface.index = index;
                    iface.ipv6_index = index;
                }
            }
        }
        let mut out: Vec<_> = grouped.into_values().collect();
        for iface in &mut out {
            iface.addresses.sort();
        }
        out.sort_by(|a, b| a.name.cmp(&b.name).then(a.stable_id.cmp(&b.stable_id)));
        Ok(out)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    Err(Error::unsupported("network interface enumeration"))
}

/// 为目标选择所选接口上的源地址，不按枚举/排序顺序挑选地址。
/// Windows 使用限定 family 接口索引的 GetBestRoute2，成功时总是 Some；
/// 其他平台返回 None，保留原生 bind_device 行为。显式源必须属于该接口。
/// 仅 operation 为 "find route on selected interface" 的 NetworkUnreachable
/// 表示本目标无路由，可在同一接口上继续尝试其他目标；其他错误必须终止。
pub fn select_source_address(
    interface: &NetworkInterface,
    destination: SocketAddr,
    explicit_source: Option<IpAddr>,
) -> Result<Option<SocketAddr>> {
    let index = interface.binding_index(destination.is_ipv6())?;
    if let Some(source) = explicit_source
        && (source.is_unspecified()
            || source.is_multicast()
            || source.is_ipv6() != destination.is_ipv6()
            || !interface.addresses.contains(&source))
    {
        return Err(Error::invalid(
            "bind_address",
            "source address must belong to the selected interface and destination family",
        ));
    }
    #[cfg(windows)]
    {
        sys::select_source(interface, index, destination, explicit_source).map(Some)
    }
    #[cfg(not(windows))]
    {
        let _ = index;
        Ok(None)
    }
}

/// 接受 macOS 接口名、Windows FriendlyName 或永久 adapter GUID；拒绝空字符串。
pub fn resolve_interface(name: &str) -> Result<NetworkInterface> {
    resolve_from(interfaces()?, name)
}

fn resolve_from(interfaces: Vec<NetworkInterface>, name: &str) -> Result<NetworkInterface> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Error::invalid(
            "interface",
            "an explicit non-empty interface is required",
        ));
    }
    let mut matches = interfaces.into_iter().filter(|iface| {
        iface.name == name
            || iface.stable_id == name
            || (cfg!(windows) && iface.stable_id.eq_ignore_ascii_case(name))
    });
    let found = matches
        .next()
        .ok_or_else(|| Error::InterfaceNotFound(name.to_owned()))?;
    if matches.next().is_some() {
        return Err(Error::invalid(
            "interface",
            "ambiguous name; select the stable adapter id",
        ));
    }
    if !found.is_up {
        return Err(Error::InterfaceDown(found.name));
    }
    Ok(found)
}

/// 在 connect 前绑定 socket2/std/Tokio socket。ipv6 必须与创建 socket 的地址族一致。
/// 调用失败后调用者必须关闭 socket；不得在同一请求上尝试无接口连接。
#[cfg(unix)]
pub fn bind_socket<S: std::os::fd::AsFd>(socket: &S, interface: &str, ipv6: bool) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let iface = resolve_interface(interface)?;
        let index = std::num::NonZeroU32::new(iface.binding_index(ipv6)?)
            .ok_or_else(|| iface.family_error(ipv6))?;
        let socket = socket2::SockRef::from(socket);
        validate_socket(&socket, ipv6)?;
        if ipv6 {
            socket.bind_device_by_index_v6(Some(index))
        } else {
            socket.bind_device_by_index_v4(Some(index))
        }
        .map_err(|e| Error::io("bind socket to selected interface", e))?;
        let actual = if ipv6 {
            socket.device_index_v6()
        } else {
            socket.device_index_v4()
        }
        .map_err(|e| Error::io("verify socket interface binding", e))?;
        if actual != Some(index) {
            return Err(Error::native(
                "verify socket interface binding",
                "kernel did not retain the selected interface",
            ));
        }
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (socket, interface, ipv6);
        Err(Error::unsupported("socket interface binding"))
    }
}

#[cfg(windows)]
pub fn bind_socket<S: std::os::windows::io::AsSocket>(
    socket: &S,
    interface: &str,
    ipv6: bool,
) -> Result<()> {
    use std::os::windows::io::AsRawSocket;
    let iface = resolve_interface(interface)?;
    let index = iface.binding_index(ipv6)?;
    let borrowed = socket2::SockRef::from(socket);
    validate_socket(&borrowed, ipv6)?;
    sys::bind(socket.as_socket().as_raw_socket() as usize, index, ipv6)
}

#[cfg(not(any(unix, windows)))]
pub fn bind_socket<S>(_: &S, _: &str, _: bool) -> Result<()> {
    Err(Error::unsupported("socket interface binding"))
}

#[cfg(any(target_os = "macos", windows))]
fn validate_socket(socket: &socket2::SockRef<'_>, ipv6: bool) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let local = socket
            .local_addr()
            .map_err(|e| Error::io("inspect socket address family", e))?;
        if local.is_ipv6() != ipv6 || (!local.is_ipv4() && !local.is_ipv6()) {
            return Err(Error::invalid(
                "socket",
                "address family does not match ipv6 argument",
            ));
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawSocket;
        // 新建但未 bind 的 Winsock socket 调用 getsockname 可返回 WSAEINVAL；
        // 使用 SO_PROTOCOL_INFOW 查询真实地址族，避免误拒绝 Tokio TcpSocket。
        if sys::is_ipv6(socket.as_raw_socket() as usize)? != ipv6 {
            return Err(Error::invalid(
                "socket",
                "address family does not match ipv6 argument",
            ));
        }
    }
    match socket.peer_addr() {
        Ok(_) => Err(Error::invalid(
            "socket",
            "interface must be selected before connecting",
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotConnected => Ok(()),
        #[cfg(windows)]
        Err(error)
            if error.raw_os_error() == Some(windows_sys::Win32::Networking::WinSock::WSAEINVAL) =>
        {
            Ok(())
        }
        Err(error) => Err(Error::io("check socket is not connected", error)),
    }
}

/// Windows IP_UNICAST_IF 为网络序；IPV6_UNICAST_IF 为主机序。
#[cfg(any(windows, test))]
fn windows_interface_option_value(index: u32, ipv6: bool) -> u32 {
    if ipv6 { index } else { index.to_be() }
}

#[cfg(windows)]
mod sys {
    use super::*;
    use windows_sys::Win32::Networking::WinSock::{
        IP_UNICAST_IF, IPPROTO_IP, IPPROTO_IPV6, IPV6_UNICAST_IF, SOCKET_ERROR, WSAGetLastError,
        getsockopt, setsockopt,
    };
    pub(super) fn select_source(
        interface: &NetworkInterface,
        index: u32,
        destination: SocketAddr,
        explicit_source: Option<IpAddr>,
    ) -> Result<SocketAddr> {
        use windows_sys::Win32::{
            Foundation::{ERROR_HOST_UNREACHABLE, ERROR_NETWORK_UNREACHABLE, ERROR_NOT_FOUND},
            NetworkManagement::IpHelper::{GetBestRoute2, MIB_IPFORWARD_ROW2},
            Networking::WinSock::SOCKADDR_INET,
        };
        let ipv6 = destination.is_ipv6();
        let destination = native_address(destination);
        let explicit = explicit_source.map(|ip| {
            let mut source = SocketAddr::new(ip, 0);
            if let SocketAddr::V6(address) = &mut source
                && address.ip().is_unicast_link_local()
            {
                address.set_scope_id(index);
            }
            native_address(source)
        });
        let mut route = MIB_IPFORWARD_ROW2::default();
        let mut source = SOCKADDR_INET::default();
        // SAFETY: 所有结构在同步调用期间有效；非零 index 限定到选定族的接口，
        // null LUID 不覆盖 index。没有在失败时重试 index=0/default route。
        let status = unsafe {
            GetBestRoute2(
                std::ptr::null(),
                index,
                explicit
                    .as_ref()
                    .map_or(std::ptr::null(), std::ptr::from_ref),
                &destination,
                0,
                &mut route,
                &mut source,
            )
        };
        if status != 0 {
            let native = std::io::Error::from_raw_os_error(status as i32);
            let error = if matches!(
                status,
                ERROR_NOT_FOUND | ERROR_NETWORK_UNREACHABLE | ERROR_HOST_UNREACHABLE
            ) {
                std::io::Error::new(std::io::ErrorKind::NetworkUnreachable, native)
            } else {
                native
            };
            return Err(Error::io("find route on selected interface", error));
        }
        let source = socket_address(source)?;
        validate_route_source(
            interface,
            index,
            route.InterfaceIndex,
            ipv6,
            source,
            explicit_source,
        )?;
        Ok(source)
    }

    fn native_address(
        address: SocketAddr,
    ) -> windows_sys::Win32::Networking::WinSock::SOCKADDR_INET {
        use windows_sys::Win32::Networking::WinSock::{SOCKADDR_IN, SOCKADDR_IN6, SOCKADDR_INET};
        let native = socket2::SockAddr::from(address);
        // SAFETY: SockAddr::from 初始化对应族的完整 Winsock 结构，按真实族读取，
        // read_unaligned 不依赖 socket2 内部 storage 的对齐。
        unsafe {
            match address {
                SocketAddr::V4(_) => SOCKADDR_INET {
                    Ipv4: std::ptr::read_unaligned(native.as_ptr().cast::<SOCKADDR_IN>()),
                },
                SocketAddr::V6(_) => SOCKADDR_INET {
                    Ipv6: std::ptr::read_unaligned(native.as_ptr().cast::<SOCKADDR_IN6>()),
                },
            }
        }
    }

    fn socket_address(
        source: windows_sys::Win32::Networking::WinSock::SOCKADDR_INET,
    ) -> Result<SocketAddr> {
        use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};
        // SAFETY: GetBestRoute2 成功后结构已初始化；先检查公共 family 再读取对应 union。
        // 源端口固定为 0，IPv6 scope/flowinfo 原样保留。
        unsafe {
            match source.si_family {
                AF_INET => Ok(SocketAddr::new(
                    IpAddr::V4(Ipv4Addr::from(
                        source.Ipv4.sin_addr.S_un.S_addr.to_ne_bytes(),
                    )),
                    0,
                )),
                AF_INET6 => Ok(SocketAddr::V6(std::net::SocketAddrV6::new(
                    Ipv6Addr::from(source.Ipv6.sin6_addr.u.Byte),
                    0,
                    source.Ipv6.sin6_flowinfo,
                    source.Ipv6.Anonymous.sin6_scope_id,
                ))),
                _ => Err(Error::native(
                    "validate selected interface route",
                    "GetBestRoute2 returned an unsupported source family",
                )),
            }
        }
    }

    fn validate_route_source(
        interface: &NetworkInterface,
        index: u32,
        route_index: u32,
        ipv6: bool,
        source: SocketAddr,
        explicit_source: Option<IpAddr>,
    ) -> Result<()> {
        let family_index = if source.is_ipv6() {
            interface.ipv6_index
        } else {
            interface.index
        };
        if route_index != index
            || source.is_ipv6() != ipv6
            || family_index != index
            || source.ip().is_unspecified()
            || source.ip().is_multicast()
            || !interface.addresses.contains(&source.ip())
            || explicit_source.is_some_and(|ip| ip != source.ip())
            || matches!(source, SocketAddr::V6(address)
                if address.scope_id() != 0 && address.scope_id() != index)
            || matches!(source, SocketAddr::V6(address)
                if address.ip().is_unicast_link_local() && address.scope_id() != index)
        {
            return Err(Error::native(
                "validate selected interface route",
                "route index or source address does not match the selected interface/source",
            ));
        }
        Ok(())
    }

    pub(super) fn bind(socket: usize, index: u32, ipv6: bool) -> Result<()> {
        let level = if ipv6 { IPPROTO_IPV6 } else { IPPROTO_IP };
        let option = if ipv6 { IPV6_UNICAST_IF } else { IP_UNICAST_IF };
        let value = windows_interface_option_value(index, ipv6);
        // SAFETY: socket 由 AsSocket 借用保证存活；value 指针及长度严格匹配 u32，系统不会保存此指针。
        let result = unsafe {
            setsockopt(
                socket,
                level,
                option,
                (&value as *const u32).cast(),
                size_of::<u32>() as i32,
            )
        };
        if result == SOCKET_ERROR {
            return Err(last_error("bind socket to selected interface"));
        }
        let mut actual = 0_u32;
        let mut length = size_of::<u32>() as i32;
        // SAFETY: 输出缓冲区和长度均有效，socket 在本次同步调用期间保持借用。
        let result = unsafe {
            getsockopt(
                socket,
                level,
                option,
                (&mut actual as *mut u32).cast(),
                &mut length,
            )
        };
        if result == SOCKET_ERROR {
            return Err(last_error("verify socket interface binding"));
        }
        // IPv4 写入使用网络序，回读的接口索引与 IPv6 一样使用主机序。
        if actual != index || length != size_of::<u32>() as i32 {
            return Err(Error::native(
                "verify socket interface binding",
                "kernel did not retain the selected interface",
            ));
        }
        Ok(())
    }
    pub(super) fn is_ipv6(socket: usize) -> Result<bool> {
        use windows_sys::Win32::Networking::WinSock::{
            AF_INET, AF_INET6, SO_PROTOCOL_INFOW, SOL_SOCKET, WSAPROTOCOL_INFOW,
        };
        let mut info = std::mem::MaybeUninit::<WSAPROTOCOL_INFOW>::uninit();
        let mut length = size_of::<WSAPROTOCOL_INFOW>() as i32;
        // SAFETY: 输出缓冲区拥有精确结构大小，socket 来自仍有效的 AsSocket 借用。
        let result = unsafe {
            getsockopt(
                socket,
                SOL_SOCKET,
                SO_PROTOCOL_INFOW,
                info.as_mut_ptr().cast(),
                &mut length,
            )
        };
        if result == SOCKET_ERROR {
            return Err(last_error("inspect socket protocol information"));
        }
        if length != size_of::<WSAPROTOCOL_INFOW>() as i32 {
            return Err(Error::native(
                "inspect socket protocol information",
                "unexpected protocol structure length",
            ));
        }
        // SAFETY: getsockopt 成功并验证写回结构大小后，整个 WSAPROTOCOL_INFOW 已初始化。
        let info = unsafe { info.assume_init() };
        match info.iAddressFamily {
            family if family == AF_INET as i32 => Ok(false),
            family if family == AF_INET6 as i32 => Ok(true),
            _ => Err(Error::invalid(
                "socket",
                "only IPv4 and IPv6 sockets support interface binding",
            )),
        }
    }
    fn last_error(operation: &'static str) -> Error {
        // SAFETY: WSAGetLastError 无指针参数，仅读取当前线程的 Winsock 错误。
        Error::io(
            operation,
            std::io::Error::from_raw_os_error(unsafe { WSAGetLastError() }),
        )
    }

    #[cfg(test)]
    mod route_tests {
        use super::*;

        #[test]
        fn sockaddr_conversion_preserves_ipv6_scope_and_ipv4_octets() {
            for address in ["192.0.2.15:7709", "[fe80::1234%7]:7709", "[::1]:7709"] {
                let mut expected: SocketAddr = address.parse().unwrap();
                expected.set_port(0);
                assert_eq!(
                    socket_address(native_address(address.parse().unwrap())).unwrap(),
                    expected
                );
            }
        }

        #[test]
        fn route_index_family_membership_and_explicit_source_are_checked() {
            let interface = NetworkInterface {
                name: "route-test".into(),
                stable_id: "route-test".into(),
                index: 7,
                ipv6_index: 7,
                is_up: true,
                is_loopback: false,
                addresses: vec![
                    "192.0.2.1".parse().unwrap(),
                    "192.0.2.2".parse().unwrap(),
                    "fe80::1".parse().unwrap(),
                ],
            };
            let source = "192.0.2.2:0".parse().unwrap();
            assert!(validate_route_source(&interface, 7, 7, false, source, None).is_ok());
            assert!(validate_route_source(&interface, 7, 8, false, source, None).is_err());
            assert!(validate_route_source(&interface, 7, 7, true, source, None).is_err());
            assert!(
                validate_route_source(
                    &interface,
                    7,
                    7,
                    false,
                    "192.0.2.3:0".parse().unwrap(),
                    None
                )
                .is_err()
            );
            assert!(
                validate_route_source(
                    &interface,
                    7,
                    7,
                    false,
                    source,
                    Some("192.0.2.1".parse().unwrap())
                )
                .is_err()
            );
            for source in ["[fe80::1]:0", "[fe80::1%8]:0"] {
                assert!(
                    validate_route_source(&interface, 7, 7, true, source.parse().unwrap(), None)
                        .is_err()
                );
            }
            assert!(
                validate_route_source(
                    &interface,
                    7,
                    7,
                    true,
                    "[fe80::1%7]:0".parse().unwrap(),
                    None
                )
                .is_ok()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn iface() -> NetworkInterface {
        NetworkInterface {
            name: "en0".into(),
            stable_id: "en0".into(),
            index: 4,
            ipv6_index: 7,
            addresses: vec!["192.0.2.1".parse().unwrap()],
            is_up: true,
            is_loopback: false,
        }
    }
    #[test]
    fn missing_down_and_ambiguous_interfaces_are_errors() {
        assert!(matches!(
            resolve_from(vec![], "en0"),
            Err(Error::InterfaceNotFound(_))
        ));
        let mut down = iface();
        down.is_up = false;
        assert!(matches!(
            resolve_from(vec![down], "en0"),
            Err(Error::InterfaceDown(_))
        ));
        assert!(resolve_from(vec![iface(), iface()], "en0").is_err());
        assert!(resolve_from(vec![iface()], " ").is_err());
    }
    #[test]
    fn missing_family_and_zero_index_never_mean_default_route() {
        let mut iface = iface();
        assert_eq!(
            iface.local_address(false).unwrap(),
            "192.0.2.1".parse::<IpAddr>().unwrap()
        );
        assert!(iface.local_address(true).is_err());
        iface.index = 0;
        assert!(iface.local_address(false).is_err());
        iface.addresses = vec![IpAddr::V4(Ipv4Addr::UNSPECIFIED)];
        iface.index = 4;
        assert!(iface.local_address(false).is_err());
    }
    #[cfg(windows)]
    #[test]
    fn windows_sockets_retain_the_selected_interface() {
        let available = interfaces().unwrap();
        let mut checked = 0;
        for ipv6 in [false, true] {
            let Some(interface) = available
                .iter()
                .find(|interface| interface.is_up && interface.local_address(ipv6).is_ok())
            else {
                continue;
            };
            let socket = socket2::Socket::new(
                if ipv6 {
                    socket2::Domain::IPV6
                } else {
                    socket2::Domain::IPV4
                },
                socket2::Type::STREAM,
                Some(socket2::Protocol::TCP),
            )
            .unwrap();
            bind_socket(&socket, &interface.stable_id, ipv6).unwrap();
            assert!(bind_socket(&socket, &interface.stable_id, !ipv6).is_err());
            checked += 1;
        }
        assert!(checked > 0, "Windows has an enabled IP interface");
    }

    #[cfg(windows)]
    #[test]
    fn windows_best_route_selects_owned_sources_on_real_interfaces() {
        let available = interfaces().unwrap();
        let mut checked = 0;
        let mut loopback_checked = false;
        for interface in available.iter().filter(|iface| iface.is_up) {
            for ipv6 in [false, true] {
                let Ok(ip) = interface.local_address(ipv6) else {
                    continue;
                };
                // Query only local destinations: no external service or traffic.
                let mut target = SocketAddr::new(ip, 7709);
                if let SocketAddr::V6(target) = &mut target
                    && target.ip().is_unicast_link_local()
                {
                    target.set_scope_id(interface.ipv6_index);
                }
                let source = select_source_address(interface, target, None)
                    .unwrap()
                    .unwrap();
                assert_eq!(source.port(), 0);
                assert_eq!(source.is_ipv6(), ipv6);
                assert!(interface.addresses.contains(&source.ip()));
                let explicit = select_source_address(interface, target, Some(source.ip()))
                    .unwrap()
                    .unwrap();
                assert_eq!(explicit.ip(), source.ip());
                assert_eq!(explicit.port(), 0);
                assert!(
                    select_source_address(
                        interface,
                        target,
                        Some(if ipv6 {
                            IpAddr::V6(Ipv6Addr::UNSPECIFIED)
                        } else {
                            IpAddr::V4(Ipv4Addr::UNSPECIFIED)
                        })
                    )
                    .is_err()
                );
                checked += 1;
                loopback_checked |= interface.is_loopback;
            }
        }
        assert!(checked > 0, "Windows has an operational IP interface");
        assert!(loopback_checked, "Windows exposes its operational loopback");
    }

    #[test]
    fn source_selection_rejects_missing_family_down_and_explicit_conflicts() {
        let mut interface = iface();
        assert!(select_source_address(&interface, "[::1]:1".parse().unwrap(), None).is_err());
        for ip in ["0.0.0.0", "192.0.2.2", "::1"] {
            assert!(
                select_source_address(
                    &interface,
                    "192.0.2.1:1".parse().unwrap(),
                    Some(ip.parse().unwrap())
                )
                .is_err()
            );
        }
        interface.index = 0;
        assert!(select_source_address(&interface, "192.0.2.1:1".parse().unwrap(), None).is_err());
        interface.index = 4;
        interface.is_up = false;
        assert!(matches!(
            select_source_address(&interface, "192.0.2.1:1".parse().unwrap(), None),
            Err(Error::InterfaceDown(_))
        ));
    }

    #[cfg(windows)]
    #[test]
    fn windows_stale_interface_index_never_queries_default_route() {
        let interface = NetworkInterface {
            name: "stale-interface".into(),
            stable_id: "stale-interface".into(),
            index: u32::MAX,
            ipv6_index: u32::MAX,
            addresses: vec!["127.0.0.1".parse().unwrap(), "::1".parse().unwrap()],
            is_up: true,
            is_loopback: true,
        };
        for target in ["127.0.0.1:1", "[::1]:1"] {
            assert!(select_source_address(&interface, target.parse().unwrap(), None).is_err());
        }
    }

    #[test]
    fn windows_option_byte_order_is_per_family() {
        assert_eq!(
            windows_interface_option_value(0x01020304, false).to_ne_bytes(),
            [1, 2, 3, 4]
        );
        assert_eq!(windows_interface_option_value(0x01020304, true), 0x01020304);
    }
}
