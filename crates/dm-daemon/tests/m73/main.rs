//! Phase 7 M7.3 against a running daemon: the shared speed limit, "Why is this slow?" with one
//! simulated server for each cause, recent folders, metered connections, and `yt-dlp` jobs that
//! end when the user cancels them.

#![allow(clippy::expect_used, clippy::unwrap_used)]

mod folders;
mod line;
mod media;
mod metered;
mod moving;
mod queues;
mod speed;
mod support;
mod watching;
