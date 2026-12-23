#![forbid(unsafe_code)]

//! `downdeck` library surface: the terminal UI (feature `tui`), the terminal-text sanitizer that the
//! thin CLI itself also uses for every server-supplied string it prints, and the MCP server
//! (feature `mcp`).

#[cfg(feature = "mcp")]
pub mod mcp;
pub mod tui;
