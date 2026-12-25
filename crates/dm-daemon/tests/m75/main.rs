//! Phase 7 M7.5: what happens to a file after a real HTTP download, minisign checks, receipts and
//! the overflow folder, with a daemon in this process (`T51`).

#![allow(clippy::expect_used, clippy::unwrap_used)]

mod after_download;
mod extraction;
mod overflow;
mod provenance;
mod remote;
mod support;
