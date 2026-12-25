//! `downdeck-plugin-host`: the out-of-process `wasmi` sandbox.
//!
//! Links `wasmi`, `serde`, `serde_json`, `sha2` and `base64` ONLY (no `dm-net`, `dm-db`,
//! `dm-storage`, `dm-postproc`, `dm-protocols`, `dm-ipc` or vault). It talks to its parent
//! exclusively through length-prefixed JSON frames on stdin/stdout; only frames ever reach stdout.
//!
//! Usage: `downdeck-plugin-host --module <abs .wasm> --sha256 <hex>`

#![forbid(unsafe_code)]
#![deny(clippy::print_stdout, clippy::print_stderr, clippy::dbg_macro)]

use std::io::{self, BufWriter, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use dm_plugins::frame::{FrameError, read_frame, write_msg};
use dm_plugins::manifest::validate_sha256_hex;
use dm_plugins::proto::{
    ErrorCode, FromHost, HostCall, HttpGetCall, Invoke, LogCall, MAX_WASM_BYTES, Outcome,
    PROTOCOL_VERSION, ToHost,
};
use dm_plugins::sandbox::{BridgeError, HostBridge, SandboxConfig, run_plugin};
use sha2::{Digest, Sha256};

/// Upper bound on the chunks of one response (the daemon needs at most `2 MiB / 256 KiB = 8`).
const MAX_RESPONSE_CHUNKS: u32 = 64;

struct StdioBridge<R: Read + Send + 'static, W: Write + Send + 'static> {
    rx: R,
    tx: W,
}

impl<R: Read + Send + 'static, W: Write + Send + 'static> StdioBridge<R, W> {
    fn send(&mut self, call: HostCall) -> bool {
        write_msg(&mut self.tx, &FromHost::Call(call)).is_ok()
    }
}

impl<R: Read + Send + 'static, W: Write + Send + 'static> HostBridge for StdioBridge<R, W> {
    fn http_get(&mut self, url: &str, max_response: usize) -> Result<Vec<u8>, BridgeError> {
        if !self.send(HostCall::HttpGet(HttpGetCall {
            url: url.to_owned(),
        })) {
            return Err(BridgeError::Denied(ErrorCode::Internal));
        }
        let mut body: Vec<u8> = Vec::new();
        let mut next_seq = 0u32;
        // Once over the limit the remaining chunks are still read (and dropped), so they can
        // never be mistaken for the answer to a later call.
        let mut too_large = false;
        loop {
            let Ok(frame) = read_frame(&mut self.rx) else {
                return Err(BridgeError::Denied(ErrorCode::Internal));
            };
            match dm_plugins::frame::decode::<ToHost>(&frame) {
                Ok(ToHost::HttpResponse(chunk)) => {
                    if chunk.seq != next_seq || next_seq >= MAX_RESPONSE_CHUNKS {
                        return Err(BridgeError::Denied(ErrorCode::Internal));
                    }
                    next_seq += 1;
                    if !too_large {
                        let Ok(bytes) = B64.decode(chunk.data_b64.as_bytes()) else {
                            return Err(BridgeError::Denied(ErrorCode::Internal));
                        };
                        match body.len().checked_add(bytes.len()) {
                            Some(total) if total <= max_response => body.extend_from_slice(&bytes),
                            _ => {
                                too_large = true;
                                body = Vec::new();
                            }
                        }
                    }
                    if chunk.last {
                        return if too_large {
                            Err(BridgeError::TooLarge)
                        } else {
                            Ok(body)
                        };
                    }
                }
                Ok(ToHost::HttpFailure(f)) => {
                    return Err(if f.fatal {
                        BridgeError::Denied(f.code)
                    } else {
                        BridgeError::Failed
                    });
                }
                Ok(ToHost::Invoke(_)) | Err(_) => {
                    return Err(BridgeError::Denied(ErrorCode::InvalidRequest));
                }
            }
        }
    }

    fn log(&mut self, level: u8, msg: &str) {
        let _ = self.send(HostCall::Log(LogCall {
            level,
            msg: msg.to_owned(),
        }));
    }
}

fn parse_args() -> Option<(PathBuf, String)> {
    let mut module = None;
    let mut sha = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        match a.to_str()? {
            "--module" => module = Some(PathBuf::from(args.next()?)),
            "--sha256" => sha = Some(args.next()?.into_string().ok()?),
            _ => return None,
        }
    }
    let sha = sha?;
    validate_sha256_hex(&sha).ok()?;
    Some((module?, sha))
}

/// Reads the module (length checked BEFORE reading) and verifies the pinned SHA-256 on the very
/// bytes that will be compiled (no TOCTOU between check and use).
fn load_module(path: &PathBuf, sha: &str) -> Result<Vec<u8>, ErrorCode> {
    let meta = std::fs::symlink_metadata(path).map_err(|_| ErrorCode::ModuleRejected)?;
    if !meta.is_file() || meta.len() > MAX_WASM_BYTES {
        return Err(ErrorCode::ModuleRejected);
    }
    let mut bytes = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_WASM_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|_| ErrorCode::ModuleRejected)?;
    if bytes.len() as u64 > MAX_WASM_BYTES {
        return Err(ErrorCode::ModuleRejected);
    }
    let digest = Sha256::digest(&bytes);
    if dm_plugins::proto::hex(&digest) != sha {
        return Err(ErrorCode::ModuleRejected);
    }
    Ok(bytes)
}

fn done(tx: &mut impl Write, outcome: Outcome) {
    let _ = write_msg(tx, &FromHost::Done(outcome));
}

fn main() -> ExitCode {
    let mut tx = BufWriter::new(io::stdout());
    // Has a buffer of its own.
    let mut rx = io::stdin();
    let Some((module, sha)) = parse_args() else {
        done(&mut tx, Outcome::failure(ErrorCode::InvalidRequest, 0));
        return ExitCode::from(2);
    };
    let wasm = match load_module(&module, &sha) {
        Ok(w) => w,
        Err(code) => {
            done(&mut tx, Outcome::failure(code, 0));
            return ExitCode::from(3);
        }
    };
    let invoke: Invoke =
        match read_frame(&mut rx).and_then(|f| dm_plugins::frame::decode::<ToHost>(&f)) {
            Ok(ToHost::Invoke(i)) if i.v == PROTOCOL_VERSION => i,
            Err(FrameError::TooLarge(_)) => {
                done(&mut tx, Outcome::failure(ErrorCode::FrameTooLarge, 0));
                return ExitCode::from(2);
            }
            Ok(_) | Err(_) => {
                done(&mut tx, Outcome::failure(ErrorCode::InvalidRequest, 0));
                return ExitCode::from(2);
            }
        };
    let Some(cfg) = SandboxConfig::clamped(invoke.fuel, invoke.max_memory_bytes) else {
        done(&mut tx, Outcome::failure(ErrorCode::InvalidRequest, 0));
        return ExitCode::from(2);
    };

    // The bridge owns stdin/stdout for the duration of the run; the final `Done` is written
    // through a fresh handle afterwards (the bridge is dropped by `run_plugin`).
    let bridge = StdioBridge { rx, tx };
    let result = run_plugin(&wasm, invoke.hook, invoke.input.as_bytes(), &cfg, bridge);
    let mut out = BufWriter::new(io::stdout());
    match result {
        Ok(run) => match String::from_utf8(run.output) {
            Ok(text) => done(
                &mut out,
                Outcome {
                    ok: true,
                    output: Some(text),
                    error: None,
                    fuel_used: run.fuel_used,
                },
            ),
            Err(_) => done(&mut out, Outcome::failure(ErrorCode::Trap, run.fuel_used)),
        },
        Err(e) => done(&mut out, Outcome::failure(e.code, e.fuel_used)),
    }
    let _ = out.flush();
    ExitCode::SUCCESS
}
