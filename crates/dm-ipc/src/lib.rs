#![forbid(unsafe_code)]

//! Feature-gated local OS-secured IPC transport (Unix Domain Sockets / custom
//! Windows `NamedPipeListener`) serving versioned `/v1/...` HTTP + WebSocket
//! JSON APIs and a zero-`reqwest`, zero-`axum` client SDK for `EASY DOWNLOAD`.

pub mod endpoint;
pub mod error;

#[cfg(feature = "client")]
pub mod client;

#[cfg(feature = "server")]
pub mod server;

pub use dm_platform;
pub use dm_protocol;
pub use endpoint::IpcEndpoint;
pub use error::IpcError;

#[cfg(feature = "client")]
pub use client::{EventStream, IpcClient};

#[cfg(feature = "server")]
pub use server::{
    ApiError, BearerToken, BoxFuture, DEFAULT_WS_INTERVAL_MS, DaemonService, MAX_IPC_BODY_BYTES,
    MAX_WS_INTERVAL_MS, MAX_WS_SUBSCRIBERS, MIN_WS_INTERVAL_MS, build_router, serve_ipc,
};
