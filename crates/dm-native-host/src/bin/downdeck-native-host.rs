//! `downdeck-native-host` — launched by the browser. Verifies its caller **before** touching stdin,
//! then speaks framed JSON protocol v1 on stdin/stdout using dedicated OS reader/writer threads
//! so a still-open stdin pipe can never hang runtime shutdown. Only frames are ever written to
//! stdout.

#![deny(clippy::print_stdout)]

use std::process::ExitCode;
use std::sync::Arc;

use dm_native_host::browsers::note_contact;
use dm_native_host::caller::{AllowList, verify_caller};
use dm_native_host::frame::DEFAULT_STALL;
use dm_native_host::session::{LocalDaemonApi, SessionEnd, run_stdio};

/// Exit status for a refused caller (missing/unknown/multiple/malformed identity).
const EXIT_CALLER_REFUSED: u8 = 3;
/// Exit status for a lost/invalid frame stream.
const EXIT_FATAL_FRAMING: u8 = 4;
/// Exit status for runtime start-up failure.
const EXIT_INTERNAL: u8 = 5;

fn main() -> ExitCode {
    let mut args: Vec<String> = Vec::new();
    for arg in std::env::args_os().skip(1) {
        match arg.into_string() {
            Ok(s) => args.push(s),
            Err(_) => return refused(),
        }
    }
    let allow = AllowList::compiled();
    let Ok(caller) = verify_caller(&args, &allow, |p| std::path::Path::new(p).is_file()) else {
        return refused();
    };
    note_contact(&caller);

    let Ok(api) = LocalDaemonApi::from_current_exe() else {
        return ExitCode::from(EXIT_INTERNAL);
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
    else {
        return ExitCode::from(EXIT_INTERNAL);
    };

    let (end, writer_thread) = runtime.block_on(run_stdio(Arc::new(api), DEFAULT_STALL));
    let _ = writer_thread.join();
    // Never hang waiting for the OS stdin reader thread when stdin stays open after a fatal frame.
    runtime.shutdown_background();

    match end {
        SessionEnd::Eof => ExitCode::SUCCESS,
        SessionEnd::Fatal(_) => ExitCode::from(EXIT_FATAL_FRAMING),
    }
}

/// Terse, non-secret diagnostic on stderr only (browsers surface stderr in their logs).
fn refused() -> ExitCode {
    eprintln!("downdeck-native-host: caller not allowed");
    ExitCode::from(EXIT_CALLER_REFUSED)
}
