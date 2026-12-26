#![forbid(unsafe_code)]

//! Feature-gated local OS-secured IPC transport (Unix Domain Sockets / custom
//! Windows `NamedPipeListener`) serving versioned `/v1/...` HTTP + WebSocket
//! JSON APIs and a zero-`reqwest`, zero-`axum` client SDK for `Downdeck`.

#[cfg(any(feature = "remote", feature = "remote-client"))]
pub mod base_path;
pub mod endpoint;
pub mod error;

#[cfg(feature = "client")]
pub mod client;

#[cfg(feature = "remote-client")]
pub(crate) mod remote_client;

#[cfg(feature = "remote-client")]
pub mod remote_tls;

#[cfg(feature = "server")]
pub mod caller;

#[cfg(feature = "server")]
pub mod server;

#[cfg(feature = "remote")]
pub mod remote;

pub use dm_platform;
pub use dm_protocol;
pub use endpoint::IpcEndpoint;
pub use error::IpcError;

#[cfg(feature = "client")]
pub use client::{EventStream, IpcClient};

#[cfg(feature = "remote-client")]
pub use remote_tls::{LeafPin, PinParseError, PinnedLeafCertVerifier, TlsPolicy};

#[cfg(feature = "server")]
pub use server::{
    ApiError, BearerToken, BoxFuture, DEFAULT_WS_INTERVAL_MS, DaemonService, FileRemoval,
    MAX_IPC_BODY_BYTES, MAX_WS_INTERVAL_MS, MAX_WS_SUBSCRIBERS, MIN_WS_INTERVAL_MS,
    RemoteKeyRecord, RouteDecl, build_router, local_route_decls, serve_ipc, serve_ipc_router,
};

#[cfg(feature = "remote")]
pub use server::{build_router_with_remote, remote_route_decls};
