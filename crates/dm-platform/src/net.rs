//! Cross-platform OS network interface enumeration, socket binding, and
//! fail-closed VPN kill-switch helpers (`OD-5.5`, `T28`).
//!
//! - **Linux:** `SO_BINDTODEVICE` (fails closed on `EPERM` with `CAP_NET_RAW` /
//!   local-IP guidance — never falls back to default route!).
//! - **macOS:** `IP_BOUND_IF` / `IPV6_BOUND_IF` via `if_nametoindex`.
//! - **Windows:** `IP_UNICAST_IF` (**big-endian** `ifindex.to_be()`!) vs
//!   `IPV6_UNICAST_IF` (**host-order** `ifindex`) per MSDN WinSock2 rules.
//! - **LocalIp:** unprivileged `bind()` to a specific adapter IP on all OSes.

use std::net::{IpAddr, SocketAddr};

use crate::error::PlatformError;

/// Discovered OS network interface metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkInterfaceInfo {
    /// OS interface name (e.g. `tun0`, `wg0`, `en0`, or Windows adapter GUID/name).
    pub name: String,
    /// Human-readable display label (e.g. `"WireGuard Tunnel"`, `"Ethernet"`).
    pub friendly_name: String,
    /// IPv4 interface index (or primary OS index).
    pub index: u32,
    /// IPv6 interface index (equals `index` on Unix; `Ipv6IfIndex` on Windows).
    pub ipv6_index: u32,
    /// Assigned unicast IPv4 / IPv6 addresses.
    pub ips: Vec<IpAddr>,
    /// Whether the interface is currently operationally UP.
    pub is_up: bool,
    /// Whether this is a loopback adapter.
    pub is_loopback: bool,
}

/// Network interface selector for outbound socket binding.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NetworkInterface {
    pub name: String,
    pub index: Option<u32>,
    /// Optional explicit local adapter IP for unprivileged `bind()` fallback.
    pub local_ip: Option<IpAddr>,
}

impl NetworkInterface {
    /// Selects an interface by OS name (or friendly name on Windows).
    pub fn by_name(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            index: None,
            local_ip: None,
        }
    }

    /// Selects an interface by explicit local IP (works unprivileged on Linux).
    pub fn by_local_ip(ip: IpAddr) -> Self {
        Self {
            name: ip.to_string(),
            index: None,
            local_ip: Some(ip),
        }
    }

    /// Interprets a persisted `bind_interface` setting: an IP literal selects by local IP
    /// ([`Self::by_local_ip`]), anything else selects by OS/friendly name ([`Self::by_name`]).
    /// Blank input yields `None`. Every outbound path (HTTP, SFTP, FTPS, BitTorrent) must use
    /// this single parser so the same setting always binds the same adapter.
    #[must_use]
    pub fn from_setting(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            None
        } else if let Ok(ip) = trimmed.parse::<IpAddr>() {
            Some(Self::by_local_ip(ip))
        } else {
            Some(Self::by_name(trimmed))
        }
    }
}

/// Active outbound NIC binding & fail-closed VPN kill-switch policy.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NetworkBindingPolicy {
    pub bind_interface: Option<NetworkInterface>,
    pub vpn_kill_switch: bool,
}

impl NetworkBindingPolicy {
    /// Verifies that the configured interface is UP when kill-switch is armed.
    /// Returns `Ok(())` when kill-switch is disabled or no interface is bound.
    pub fn check_kill_switch(&self) -> Result<(), PlatformError> {
        if !self.vpn_kill_switch {
            return Ok(());
        }
        let Some(ref nic) = self.bind_interface else {
            return Ok(());
        };
        if !is_interface_up(nic) {
            return Err(PlatformError::Unsupported(format!(
                "VPN kill-switch active: bound interface `{}` is down or missing",
                nic.name
            )));
        }
        Ok(())
    }
}

/// Enumerates live OS network interfaces (`GetAdaptersAddresses` on Windows;
/// `getifaddrs` + `if_nametoindex` on Linux/macOS — zero new crates).
pub fn list_network_interfaces() -> Result<Vec<NetworkInterfaceInfo>, PlatformError> {
    #[cfg(windows)]
    {
        windows_net::list_interfaces()
    }
    #[cfg(unix)]
    {
        unix_net::list_interfaces()
    }
}

/// Returns `true` iff `nic` currently exists on the OS and is operationally UP.
pub fn is_interface_up(nic: &NetworkInterface) -> bool {
    let Ok(ifaces) = list_network_interfaces() else {
        return false;
    };
    ifaces.iter().any(|info| {
        if !info.is_up {
            return false;
        }
        if let Some(ip) = nic.local_ip {
            return info.ips.contains(&ip);
        }
        if let Some(idx) = nic.index
            && idx != 0
            && (info.index == idx || info.ipv6_index == idx)
        {
            return true;
        }
        info.name.eq_ignore_ascii_case(&nic.name)
            || info.friendly_name.eq_ignore_ascii_case(&nic.name)
    })
}

/// Resolves `(ipv4_ifindex, ipv6_ifindex)` for a named interface.
pub fn resolve_interface_indices(nic: &NetworkInterface) -> Result<(u32, u32), PlatformError> {
    if let Some(idx) = nic.index {
        return Ok((idx, idx));
    }
    let ifaces = list_network_interfaces()?;
    if let Some(found) = ifaces.iter().find(|info| {
        info.name.eq_ignore_ascii_case(&nic.name)
            || info.friendly_name.eq_ignore_ascii_case(&nic.name)
            || nic.local_ip.is_some_and(|ip| info.ips.contains(&ip))
    }) {
        return Ok((found.index, found.ipv6_index));
    }
    Err(PlatformError::NotFound(format!(
        "network interface `{}` not found",
        nic.name
    )))
}

/// Validates that `nic` exists and can be targeted on this host.
pub fn bind_socket_to_interface(nic: &NetworkInterface) -> Result<(), PlatformError> {
    if nic.local_ip.is_some() {
        if !is_interface_up(nic) {
            return Err(PlatformError::NotFound(format!(
                "local adapter IP `{}` is not assigned to an active interface",
                nic.name
            )));
        }
        return Ok(());
    }
    let _ = resolve_interface_indices(nic)?;
    Ok(())
}

/// Encodes a Windows `IP_UNICAST_IF` option value (network byte order / big-endian).
#[must_use]
pub const fn windows_ipv4_unicast_if_value(ifindex: u32) -> u32 {
    ifindex.to_be()
}

/// Encodes a Windows `IPV6_UNICAST_IF` option value (host byte order).
#[must_use]
pub const fn windows_ipv6_unicast_if_value(ifindex: u32) -> u32 {
    ifindex
}

/// Binds an open raw TCP or UDP socket handle to `nic` before calling `connect()`.
///
/// - When `nic.local_ip` is set, callers should bind the socket to
///   `SocketAddr::new(ip, 0)` (works unprivileged on all OSes).
/// - On Linux, `SO_BINDTODEVICE` fails closed on `EPERM` (`OD-5.5`) with clear
///   guidance to grant `CAP_NET_RAW` or bind a local adapter IP.
/// - On macOS, uses `IP_BOUND_IF` / `IPV6_BOUND_IF`.
/// - On Windows, uses `IP_UNICAST_IF` (`ifindex.to_be()`) / `IPV6_UNICAST_IF` (`ifindex`).
#[cfg(windows)]
pub fn bind_raw_socket_to_interface(
    sock: std::os::windows::io::RawSocket,
    is_ipv6: bool,
    nic: &NetworkInterface,
) -> Result<(), PlatformError> {
    if nic.local_ip.is_some() {
        return Ok(());
    }
    let (v4_idx, v6_idx) = resolve_interface_indices(nic)?;
    windows_net::bind_socket(sock, is_ipv6, v4_idx, v6_idx, &nic.name)
}

#[cfg(unix)]
pub fn bind_raw_socket_to_interface(
    fd: std::os::unix::io::RawFd,
    is_ipv6: bool,
    nic: &NetworkInterface,
) -> Result<(), PlatformError> {
    if nic.local_ip.is_some() {
        return Ok(());
    }
    unix_net::bind_socket(fd, is_ipv6, nic)
}

/// Helper returning the local bind `SocketAddr` when `nic` specifies an IP.
pub fn local_bind_addr(
    nic: &NetworkInterface,
    target_is_ipv6: bool,
) -> Result<Option<SocketAddr>, PlatformError> {
    let Some(ip) = nic.local_ip else {
        return Ok(None);
    };
    if ip.is_ipv6() != target_is_ipv6 {
        return Err(PlatformError::Unsupported(format!(
            "bound local IP `{ip}` address family does not match target"
        )));
    }
    Ok(Some(SocketAddr::new(ip, 0)))
}

#[cfg(windows)]
mod windows_net {
    use std::ffi::CStr;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use std::os::windows::io::RawSocket;
    use std::ptr;

    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_NO_DATA, ERROR_SUCCESS};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
        GetAdaptersAddresses, IF_TYPE_SOFTWARE_LOOPBACK, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows_sys::Win32::Networking::WinSock::{
        AF_INET, AF_INET6, AF_UNSPEC, IP_UNICAST_IF, IPPROTO_IP, IPPROTO_IPV6, IPV6_UNICAST_IF,
        SOCKADDR_IN, SOCKADDR_IN6, SOCKET, SOCKET_ERROR, setsockopt,
    };

    use super::{
        NetworkInterfaceInfo, windows_ipv4_unicast_if_value, windows_ipv6_unicast_if_value,
    };
    use crate::error::PlatformError;

    pub fn list_interfaces() -> Result<Vec<NetworkInterfaceInfo>, PlatformError> {
        let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
        let mut buf_len: u32 = 16 * 1024;
        // 8-byte aligned backing allocation (`Vec<u64>`) avoids alignment UB when casting to `IP_ADAPTER_ADDRESSES_LH`.
        let mut buf: Vec<u64> = vec![0u64; (buf_len as usize).div_ceil(8)];

        let mut rc = ERROR_BUFFER_OVERFLOW;
        for _ in 0..4 {
            // SAFETY: `buf` is a writable 8-byte-aligned allocation of at least `buf_len` bytes.
            rc = unsafe {
                GetAdaptersAddresses(
                    u32::from(AF_UNSPEC),
                    flags,
                    ptr::null(),
                    buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>(),
                    &raw mut buf_len,
                )
            };
            if rc != ERROR_BUFFER_OVERFLOW {
                break;
            }
            buf.resize((buf_len as usize).div_ceil(8), 0u64);
        }
        if rc == ERROR_NO_DATA {
            return Ok(Vec::new());
        }
        if rc != ERROR_SUCCESS {
            return Err(PlatformError::Io(std::io::Error::from_raw_os_error(
                i32::try_from(rc).unwrap_or(-1),
            )));
        }

        let mut out = Vec::new();
        let mut cur: *const IP_ADAPTER_ADDRESSES_LH =
            buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        while !cur.is_null() {
            // SAFETY: `GetAdaptersAddresses` succeeded and initialized the linked list inside `buf`.
            let adapter = unsafe { &*cur };
            // SAFETY: `AdapterName` is a NUL-terminated ANSI string owned by `buf`.
            let name = if adapter.AdapterName.is_null() {
                String::new()
            } else {
                unsafe { CStr::from_ptr(adapter.AdapterName.cast::<i8>()) }
                    .to_string_lossy()
                    .into_owned()
            };
            let friendly_name = read_wide_z(adapter.FriendlyName);
            // SAFETY: `Anonymous1.Anonymous` holds `(Length, IfIndex)` initialized by Win32.
            let index = unsafe { adapter.Anonymous1.Anonymous.IfIndex };
            let ipv6_index = adapter.Ipv6IfIndex;
            let is_up = adapter.OperStatus == IfOperStatusUp;
            let is_loopback = adapter.IfType == IF_TYPE_SOFTWARE_LOOPBACK;

            let mut ips = Vec::new();
            let mut ua = adapter.FirstUnicastAddress;
            while !ua.is_null() {
                // SAFETY: `ua` points to a valid `IP_ADAPTER_UNICAST_ADDRESS_LH` inside `buf`.
                let addr_entry = unsafe { &*ua };
                let sa = addr_entry.Address.lpSockaddr;
                if !sa.is_null() {
                    // SAFETY: `sa` points to a valid WinSock sockaddr header inside `buf`.
                    let family = unsafe { (*sa).sa_family };
                    if family == AF_INET {
                        // SAFETY: `family == AF_INET` guarantees `SOCKADDR_IN` bytes are valid;
                        // `read_unaligned` avoids assuming stricter than 2-byte `SOCKADDR` alignment.
                        let sin = unsafe { ptr::read_unaligned(sa.cast::<SOCKADDR_IN>()) };
                        // SAFETY: `S_addr` is initialized for IPv4 addresses.
                        let raw_ip = unsafe { sin.sin_addr.S_un.S_addr }.to_ne_bytes();
                        ips.push(IpAddr::V4(Ipv4Addr::from(raw_ip)));
                    } else if family == AF_INET6 {
                        // SAFETY: `family == AF_INET6` guarantees `SOCKADDR_IN6` bytes are valid;
                        // `read_unaligned` avoids assuming stricter than 2-byte `SOCKADDR` alignment.
                        let sin6 = unsafe { ptr::read_unaligned(sa.cast::<SOCKADDR_IN6>()) };
                        // SAFETY: `Byte` holds the 16-byte IPv6 address.
                        let raw_ip = unsafe { sin6.sin6_addr.u.Byte };
                        ips.push(IpAddr::V6(Ipv6Addr::from(raw_ip)));
                    }
                }
                ua = addr_entry.Next;
            }

            out.push(NetworkInterfaceInfo {
                name,
                friendly_name,
                index,
                ipv6_index,
                ips,
                is_up,
                is_loopback,
            });
            cur = adapter.Next;
        }
        Ok(out)
    }

    fn read_wide_z(ptr_w: *const u16) -> String {
        if ptr_w.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        // SAFETY: `FriendlyName` is a NUL-terminated UTF-16 string owned by the adapter buffer.
        while len < 1024 && unsafe { *ptr_w.add(len) } != 0 {
            len += 1;
        }
        // SAFETY: `len` UTF-16 code units are initialized and non-null.
        let slice = unsafe { std::slice::from_raw_parts(ptr_w, len) };
        String::from_utf16_lossy(slice)
    }

    pub fn bind_socket(
        sock: RawSocket,
        is_ipv6: bool,
        v4_idx: u32,
        v6_idx: u32,
        nic_name: &str,
    ) -> Result<(), PlatformError> {
        let s: SOCKET = SOCKET::try_from(sock).map_err(|_| {
            PlatformError::InvalidInput("socket handle exceeds pointer width".to_owned())
        })?;
        let (level, optname, optval): (i32, i32, u32) = if is_ipv6 {
            let idx = if v6_idx != 0 { v6_idx } else { v4_idx };
            if idx == 0 {
                return Err(PlatformError::NotFound(format!(
                    "interface `{nic_name}` has no IPv6 interface index"
                )));
            }
            // MSDN WinSock2: IPV6_UNICAST_IF expects HOST byte order.
            (
                IPPROTO_IPV6,
                IPV6_UNICAST_IF,
                windows_ipv6_unicast_if_value(idx),
            )
        } else {
            if v4_idx == 0 {
                return Err(PlatformError::NotFound(format!(
                    "interface `{nic_name}` has no IPv4 interface index"
                )));
            }
            // MSDN WinSock2: IP_UNICAST_IF expects NETWORK byte order (`to_be()`).
            (
                IPPROTO_IP,
                IP_UNICAST_IF,
                windows_ipv4_unicast_if_value(v4_idx),
            )
        };
        let bytes = optval.to_ne_bytes();
        // SAFETY: `s` is a valid WinSock handle owned by the caller; `bytes` holds a 4-byte DWORD.
        let rc = unsafe {
            setsockopt(
                s,
                level,
                optname,
                bytes.as_ptr(),
                i32::try_from(bytes.len()).unwrap_or(4),
            )
        };
        if rc == SOCKET_ERROR {
            return Err(PlatformError::Io(std::io::Error::last_os_error()));
        }
        Ok(())
    }
}

#[cfg(unix)]
mod unix_net {
    use std::collections::BTreeMap;
    use std::ffi::{CStr, CString};
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use std::os::unix::io::RawFd;
    use std::ptr;

    use super::{NetworkInterface, NetworkInterfaceInfo};
    use crate::error::PlatformError;

    pub fn list_interfaces() -> Result<Vec<NetworkInterfaceInfo>, PlatformError> {
        let mut head: *mut libc::ifaddrs = ptr::null_mut();
        // SAFETY: `head` is a valid out-pointer; freed unconditionally with `freeifaddrs`.
        let rc = unsafe { libc::getifaddrs(&raw mut head) };
        if rc != 0 {
            return Err(PlatformError::Io(std::io::Error::last_os_error()));
        }

        let mut map: BTreeMap<String, NetworkInterfaceInfo> = BTreeMap::new();
        let mut cur = head;
        while !cur.is_null() {
            // SAFETY: `cur` is a valid element of the `getifaddrs` linked list.
            let ifa = unsafe { &*cur };
            if !ifa.ifa_name.is_null() {
                // SAFETY: `ifa_name` is a NUL-terminated C string from `getifaddrs`.
                let name = unsafe { CStr::from_ptr(ifa.ifa_name) }
                    .to_string_lossy()
                    .into_owned();
                let is_up = (ifa.ifa_flags & (libc::IFF_UP as u32)) != 0
                    && (ifa.ifa_flags & (libc::IFF_RUNNING as u32)) != 0;
                let is_loopback = (ifa.ifa_flags & (libc::IFF_LOOPBACK as u32)) != 0;
                let entry = map.entry(name.clone()).or_insert_with(|| {
                    // SAFETY: `ifa_name` is a valid NUL-terminated C string.
                    let idx = unsafe { libc::if_nametoindex(ifa.ifa_name) };
                    NetworkInterfaceInfo {
                        friendly_name: name.clone(),
                        name,
                        index: idx,
                        ipv6_index: idx,
                        ips: Vec::new(),
                        is_up,
                        is_loopback,
                    }
                });
                entry.is_up |= is_up;
                entry.is_loopback |= is_loopback;

                if !ifa.ifa_addr.is_null() {
                    // SAFETY: `ifa_addr` points to a valid `sockaddr` header.
                    let family = i32::from(unsafe { (*ifa.ifa_addr).sa_family });
                    if family == libc::AF_INET {
                        // SAFETY: `sa_family == AF_INET` guarantees `sockaddr_in` bytes;
                        // `read_unaligned` avoids assuming stricter than `sockaddr` alignment.
                        let sin = unsafe {
                            ptr::read_unaligned(ifa.ifa_addr.cast::<libc::sockaddr_in>())
                        };
                        let ip = IpAddr::V4(Ipv4Addr::from(sin.sin_addr.s_addr.to_ne_bytes()));
                        if !entry.ips.contains(&ip) {
                            entry.ips.push(ip);
                        }
                    } else if family == libc::AF_INET6 {
                        // SAFETY: `sa_family == AF_INET6` guarantees `sockaddr_in6` bytes;
                        // `read_unaligned` avoids assuming stricter than `sockaddr` alignment.
                        let sin6 = unsafe {
                            ptr::read_unaligned(ifa.ifa_addr.cast::<libc::sockaddr_in6>())
                        };
                        let ip = IpAddr::V6(Ipv6Addr::from(sin6.sin6_addr.s6_addr));
                        if !entry.ips.contains(&ip) {
                            entry.ips.push(ip);
                        }
                    }
                }
            }
            cur = ifa.ifa_next;
        }

        // SAFETY: `head` was allocated by `getifaddrs` and is freed exactly once here.
        unsafe { libc::freeifaddrs(head) };
        Ok(map.into_values().collect())
    }

    #[cfg(target_os = "linux")]
    pub fn bind_socket(
        fd: RawFd,
        _is_ipv6: bool,
        nic: &NetworkInterface,
    ) -> Result<(), PlatformError> {
        if nic.name.trim().is_empty() {
            return Err(PlatformError::InvalidInput(
                "interface name must not be empty (empty SO_BINDTODEVICE unbinds the socket!)"
                    .to_owned(),
            ));
        }
        if nic.name.len() >= libc::IFNAMSIZ {
            return Err(PlatformError::InvalidInput(format!(
                "interface name `{}` exceeds IFNAMSIZ ({})",
                nic.name,
                libc::IFNAMSIZ - 1
            )));
        }
        let cname = CString::new(nic.name.as_str())
            .map_err(|_| PlatformError::InvalidInput("interface name contains NUL".to_owned()))?;
        let bytes = cname.as_bytes_with_nul();
        // SAFETY: `fd` is owned by the caller; `bytes` is a NUL-terminated device name buffer.
        let rc = unsafe {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_BINDTODEVICE,
                bytes.as_ptr().cast::<libc::c_void>(),
                libc::socklen_t::try_from(bytes.len()).unwrap_or(0),
            )
        };
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EPERM) {
                return Err(PlatformError::Unsupported(format!(
                    "SO_BINDTODEVICE on `{}` failed with EPERM (fail-closed per OD-5.5): grant CAP_NET_RAW to downdeck-daemon or bind a local adapter IP instead",
                    nic.name
                )));
            }
            return Err(PlatformError::Io(err));
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub fn bind_socket(
        fd: RawFd,
        is_ipv6: bool,
        nic: &NetworkInterface,
    ) -> Result<(), PlatformError> {
        let idx = match nic.index {
            Some(i) if i != 0 => i,
            _ => {
                let cname = CString::new(nic.name.as_str()).map_err(|_| {
                    PlatformError::InvalidInput("interface name contains NUL".to_owned())
                })?;
                // SAFETY: `cname` is a valid NUL-terminated interface name.
                let found = unsafe { libc::if_nametoindex(cname.as_ptr()) };
                if found == 0 {
                    return Err(PlatformError::NotFound(format!(
                        "network interface `{}` not found",
                        nic.name
                    )));
                }
                found
            }
        };
        let (level, optname) = if is_ipv6 {
            (libc::IPPROTO_IPV6, libc::IPV6_BOUND_IF)
        } else {
            (libc::IPPROTO_IP, libc::IP_BOUND_IF)
        };
        // SAFETY: `fd` is owned by the caller; `idx` is a valid `u32` interface index.
        let rc = unsafe {
            libc::setsockopt(
                fd,
                level,
                optname,
                (&raw const idx).cast::<libc::c_void>(),
                libc::socklen_t::try_from(std::mem::size_of::<u32>()).unwrap_or(4),
            )
        };
        if rc != 0 {
            return Err(PlatformError::Io(std::io::Error::last_os_error()));
        }
        Ok(())
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub fn bind_socket(
        _fd: RawFd,
        _is_ipv6: bool,
        nic: &NetworkInterface,
    ) -> Result<(), PlatformError> {
        let _ = CString::new(nic.name.as_str());
        Err(PlatformError::Unsupported(format!(
            "interface binding for `{}` unsupported on this Unix OS",
            nic.name
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_interfaces_finds_loopback_and_missing_nic_fails_kill_switch() {
        let ifaces = list_network_interfaces().expect("list_network_interfaces");
        assert!(
            !ifaces.is_empty(),
            "expected at least one OS network interface"
        );
        let policy = NetworkBindingPolicy {
            bind_interface: Some(NetworkInterface::by_name("downdeck-nonexistent-tun99")),
            vpn_kill_switch: true,
        };
        assert!(policy.check_kill_switch().is_err());
    }

    #[test]
    fn windows_unicast_if_endianness_matches_msdn() {
        let idx: u32 = 0x0102_0304;
        assert_eq!(windows_ipv4_unicast_if_value(idx), idx.to_be());
        assert_eq!(windows_ipv6_unicast_if_value(idx), idx);
    }

    #[test]
    fn index_zero_never_matches_up_interface() {
        let nic = NetworkInterface {
            name: "downdeck-nonexistent-zero".to_owned(),
            index: Some(0),
            local_ip: None,
        };
        assert!(
            !is_interface_up(&nic),
            "Some(0) must never falsely match an IPv4-only or IPv6-only adapter"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_bind_rejects_empty_and_oversize_interface_names() {
        use std::net::TcpListener;
        use std::os::unix::io::AsRawFd as _;
        let tcp = TcpListener::bind("127.0.0.1:0").expect("tcp");
        assert!(
            bind_raw_socket_to_interface(tcp.as_raw_fd(), false, &NetworkInterface::by_name(""))
                .is_err()
        );
        assert!(
            bind_raw_socket_to_interface(tcp.as_raw_fd(), false, &NetworkInterface::by_name("   "))
                .is_err()
        );
        assert!(
            bind_raw_socket_to_interface(
                tcp.as_raw_fd(),
                false,
                &NetworkInterface::by_name("a".repeat(libc::IFNAMSIZ))
            )
            .is_err()
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_binds_real_local_interface_ipv4_and_ipv6() {
        use std::net::{TcpListener, UdpSocket};
        use std::os::windows::io::AsRawSocket as _;

        let ifaces = list_network_interfaces().expect("list_network_interfaces");
        if let Some(v4) = ifaces.iter().find(|i| i.is_up && i.index != 0) {
            let nic = NetworkInterface {
                name: v4.name.clone(),
                index: Some(v4.index),
                local_ip: None,
            };
            let tcp = TcpListener::bind("0.0.0.0:0").expect("tcp");
            bind_raw_socket_to_interface(tcp.as_raw_socket(), false, &nic)
                .expect("IP_UNICAST_IF bind succeeds");
        }
        if let Some(v6) = ifaces.iter().find(|i| i.is_up && i.ipv6_index != 0) {
            let nic = NetworkInterface {
                name: v6.name.clone(),
                index: Some(v6.ipv6_index),
                local_ip: None,
            };
            if let Ok(udp) = UdpSocket::bind("[::]:0") {
                bind_raw_socket_to_interface(udp.as_raw_socket(), true, &nic)
                    .expect("IPV6_UNICAST_IF bind succeeds");
            }
        }
    }
}
