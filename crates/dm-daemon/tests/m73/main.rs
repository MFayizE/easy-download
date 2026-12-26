//! Phase 7 M7.3 against a running daemon: the shared speed limit, "Why is this slow?" with one
//! simulated server for each cause, recent folders, metered connections, and `yt-dlp` jobs that
//! end when the user cancels them.

#![allow(clippy::expect_used, clippy::unwrap_used)]

mod access;
mod folders;
mod line;
mod media;
mod metered;
mod moving;
mod queues;
mod removal;
mod speed;
mod support;
#[allow(dead_code)] // the tests of the engine use the rest
#[path = "../../../dm-protocols/tests/swarm/mod.rs"]
mod swarm;
mod torrents;
mod watching;
