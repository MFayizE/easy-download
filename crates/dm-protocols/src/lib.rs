#![forbid(unsafe_code)]

//! Multi-protocol download drivers for `Downdeck` (`Phase 5`).
//!
//! Milestone 5.1 provides bounded, XXE-safe Metalink v4 (RFC 5854) and v3 XML
//! parsing plus concurrent multi-mirror swarming over `dm-net`.

pub mod cloud;
pub mod ftps;
pub mod hooks;
pub mod metalink;
pub mod sftp;
pub mod site_login;
pub mod stream;
pub mod torrent;

use std::collections::BTreeMap;

use dm_core::error::NetError;
use dm_core::traits::BoxFuture;
use dm_net::{SecureHttpTransport, SimpleHttpResponse};
use dm_protocol::Redacted;
use dm_protocol::v1::ProxySpec;
use tokio_util::sync::CancellationToken;

/// [`SecureHttpTransport::get_bounded`] without its last filter. All callers here share one
/// compiled copy of it.
#[allow(clippy::too_many_arguments)] // those of the transport
pub(crate) fn get_bounded<'a>(
    transport: &'a SecureHttpTransport,
    url: &'a str,
    headers: BTreeMap<String, Redacted<String>>,
    referrer: Option<&'a str>,
    proxy: Option<&'a ProxySpec>,
    allow_private_network: bool,
    max_bytes: usize,
    cancel: CancellationToken,
) -> BoxFuture<'a, Result<SimpleHttpResponse, NetError>> {
    Box::pin(transport.get_bounded(
        url,
        headers,
        referrer,
        proxy,
        allow_private_network,
        None,
        max_bytes,
        cancel,
    ))
}
