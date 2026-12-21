#![forbid(unsafe_code)]

//! `ezdl` library surface: the terminal UI (feature `tui`) and the terminal-text sanitizer that the
//! thin CLI itself also uses for every server-supplied string it prints.

pub mod tui;
