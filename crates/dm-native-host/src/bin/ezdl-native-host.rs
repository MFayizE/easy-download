//! `ezdl-native-host` — launched by the browser. Verifies its caller **before** touching stdin,
//! then speaks framed JSON protocol v1 on stdin/stdout. Only frames are ever written to stdout.

#![deny(clippy::print_stdout)]

use std::process::ExitCode;

use dm_native_host::caller::{AllowList, verify_caller};
use dm_native_host::frame::DEFAULT_STALL;
use dm_native_host::serve::{SessionEnd, serve};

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
    if verify_caller(&args, &allow, |p| std::path::Path::new(p).is_file()).is_err() {
        return refused();
    }

    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
    else {
        return ExitCode::from(EXIT_INTERNAL);
    };
    runtime.block_on(async {
        let mut stdin = tokio::io::stdin();
        let mut stdout = tokio::io::stdout();
        match serve(&mut stdin, &mut stdout, DEFAULT_STALL).await {
            SessionEnd::Eof => ExitCode::SUCCESS,
            SessionEnd::Fatal(_) => ExitCode::from(EXIT_FATAL_FRAMING),
        }
    })
}

/// Terse, non-secret diagnostic on stderr only (browsers surface stderr in their logs).
fn refused() -> ExitCode {
    eprintln!("ezdl-native-host: caller not allowed");
    ExitCode::from(EXIT_CALLER_REFUSED)
}
