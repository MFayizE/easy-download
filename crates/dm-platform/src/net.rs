use crate::error::PlatformError;

/// Network interface selector for Phase 5 NIC binding (`SO_BINDTODEVICE` on
/// Linux, `IP_BOUND_IF` on macOS, `IP_UNICAST_IF` / local IP bind on Windows).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NetworkInterface {
    pub name: String,
    pub index: Option<u32>,
}

/// Phase 5 extension boundary for binding an outbound socket to a specific
/// network interface (e.g., VPN interface kill-switch).
///
/// Implemented in Phase 5; returns [`PlatformError::Unsupported`] in Phase 1.
pub fn bind_socket_to_interface(nic: &NetworkInterface) -> Result<(), PlatformError> {
    Err(PlatformError::Unsupported(format!(
        "NIC binding for `{}` is scheduled for Phase 5",
        nic.name
    )))
}
