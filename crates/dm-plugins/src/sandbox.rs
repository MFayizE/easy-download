//! Hardened `wasmi` sandbox: the only place guest WebAssembly is compiled and run.
//!
//! Hardening (all mandatory, see [`engine_config`]):
//! - `consume_fuel(true)` with a per-invocation budget (default [`DEFAULT_FUEL`]);
//! - `enforced_limits(EnforcedLimits::strict())` (wasmi enforces **no** structural limits by default);
//! - `allow_start_fn(false)` (a `start` section is refused before any guest code can run);
//! - validating [`Module::new`] only;
//! - no WASI: the sole imports are `env::host_http_get` and `env::host_log`; any other import is
//!   refused with [`ErrorCode::CapabilityDenied`] before instantiation;
//! - [`StoreLimiter`]: linear memory `<= 32 MiB`, `<= 10 000` table elements, one instance,
//!   one memory.
//!
//! Plugin ABI v1 (guest exports): `memory`, `downdeck_alloc(len: i32) -> i32` (host copies the hook
//! input there) and `downdeck_extract` / `downdeck_post_hook` `(in_ptr: i32, in_len: i32) -> i64` returning
//! `(out_ptr << 32) | out_len` of the JSON output inside guest memory.

use wasmi::errors::LimiterError;
use wasmi::{
    Caller, Config, EnforcedLimits, Engine, Error, Extern, ExternType, Linker, Memory, Module,
    ResourceLimiter, Store, TrapCode, ValType,
};

use crate::proto::{
    DEFAULT_FUEL, ErrorCode, Hook, MAX_FUEL, MAX_HTTP_CALLS, MAX_HTTP_RESPONSE_BYTES,
    MAX_INPUT_BYTES, MAX_LOG_BYTES, MAX_LOGS_PER_CALL, MAX_MEMORY_BYTES, MAX_OUTPUT_BYTES,
    MAX_URL_BYTES, MAX_WASM_BYTES,
};

/// Table element ceiling.
pub const MAX_TABLE_ELEMENTS: usize = 10_000;

/// Tunable (but always capped) per-invocation limits.
#[derive(Debug, Clone, Copy)]
pub struct SandboxConfig {
    pub fuel: u64,
    pub max_memory_bytes: usize,
    pub max_http_calls: u32,
}

impl Default for SandboxConfig {
    fn default() -> Self {
        Self {
            fuel: DEFAULT_FUEL,
            max_memory_bytes: MAX_MEMORY_BYTES,
            max_http_calls: MAX_HTTP_CALLS,
        }
    }
}

impl SandboxConfig {
    /// Clamps requested values to the hard ceilings. `None` when a value is zero.
    #[must_use]
    pub fn clamped(fuel: u64, max_memory_bytes: u64) -> Option<Self> {
        if fuel == 0 || max_memory_bytes == 0 {
            return None;
        }
        Some(Self {
            fuel: fuel.min(MAX_FUEL),
            max_memory_bytes: usize::try_from(max_memory_bytes)
                .unwrap_or(MAX_MEMORY_BYTES)
                .min(MAX_MEMORY_BYTES),
            max_http_calls: MAX_HTTP_CALLS,
        })
    }
}

/// Outcome of a mediated capability call that did not return data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeError {
    /// Capability violation: aborts the invocation with this code.
    Denied(ErrorCode),
    /// Non-fatal failure (the guest sees `-1`).
    Failed,
    /// Response exceeded the response cap (the guest sees `-2`).
    TooLarge,
}

/// Daemon-side mediation of the two host functions. The stdio implementation lives in the host
/// binary; tests supply in-process mocks.
pub trait HostBridge: Send + 'static {
    /// Performs a capability-checked `GET`; returns at most `max_response` bytes.
    fn http_get(&mut self, url: &str, max_response: usize) -> Result<Vec<u8>, BridgeError>;
    /// Receives one sanitised, bounded log line.
    fn log(&mut self, level: u8, msg: &str);
}

/// A failed run: closed code plus the fuel burnt before failing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SandboxError {
    pub code: ErrorCode,
    pub fuel_used: u64,
}

/// A successful run.
#[derive(Debug)]
pub struct RunOutput {
    pub output: Vec<u8>,
    pub fuel_used: u64,
}

/// `wasmi::ResourceLimiter` with hard ceilings; denied growth traps the guest.
#[derive(Debug)]
pub struct StoreLimiter {
    memory_cap: usize,
    memory_exceeded: bool,
}

impl StoreLimiter {
    fn new(memory_cap: usize) -> Self {
        Self {
            memory_cap: memory_cap.min(MAX_MEMORY_BYTES),
            memory_exceeded: false,
        }
    }
}

impl ResourceLimiter for StoreLimiter {
    fn memory_growing(
        &mut self,
        _current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> Result<bool, LimiterError> {
        if desired > self.memory_cap || maximum.is_some_and(|m| desired > m) {
            self.memory_exceeded = true;
            return Err(LimiterError::ResourceLimiterDeniedAllocation);
        }
        Ok(true)
    }

    fn table_growing(
        &mut self,
        _current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> Result<bool, LimiterError> {
        if desired > MAX_TABLE_ELEMENTS || maximum.is_some_and(|m| desired > m) {
            return Err(LimiterError::ResourceLimiterDeniedAllocation);
        }
        Ok(true)
    }

    fn instances(&self) -> usize {
        1
    }
    fn tables(&self) -> usize {
        4
    }
    fn memories(&self) -> usize {
        1
    }
}

struct State<B: HostBridge> {
    limiter: StoreLimiter,
    bridge: B,
    max_http_calls: u32,
    http_calls: u32,
    logs: u32,
    fatal: Option<ErrorCode>,
}

/// The hardened engine configuration (exposed so tests assert it stays hardened).
#[must_use]
pub fn engine_config() -> Config {
    let mut cfg = Config::default();
    cfg.consume_fuel(true);
    cfg.enforced_limits(EnforcedLimits::strict());
    cfg.allow_start_fn(false);
    cfg
}

fn trap(state_code: &mut Option<ErrorCode>, code: ErrorCode) -> Error {
    *state_code = Some(code);
    Error::new("plugin host call aborted")
}

fn guest_memory<B: HostBridge>(caller: &Caller<'_, State<B>>) -> Option<Memory> {
    match caller.get_export("memory") {
        Some(Extern::Memory(m)) => Some(m),
        _ => None,
    }
}

fn read_guest<B: HostBridge>(
    caller: &Caller<'_, State<B>>,
    mem: Memory,
    ptr: i32,
    len: i32,
    cap: usize,
) -> Option<Vec<u8>> {
    let (ptr, len) = (usize::try_from(ptr).ok()?, usize::try_from(len).ok()?);
    if len > cap || ptr.checked_add(len)? > mem.data_size(caller) {
        return None;
    }
    let mut buf = vec![0u8; len];
    mem.read(caller, ptr, &mut buf).ok()?;
    Some(buf)
}

fn sanitize_log(raw: &[u8]) -> String {
    String::from_utf8_lossy(&raw[..raw.len().min(MAX_LOG_BYTES)])
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn link<B: HostBridge>(engine: &Engine) -> Result<Linker<State<B>>, Error> {
    let mut linker: Linker<State<B>> = Linker::new(engine);
    linker.func_wrap(
        "env",
        "host_http_get",
        |mut caller: Caller<'_, State<B>>,
         url_ptr: i32,
         url_len: i32,
         out_ptr: i32,
         out_cap: i32|
         -> Result<i32, Error> {
            if caller.data().http_calls >= caller.data().max_http_calls {
                return Err(trap(
                    &mut caller.data_mut().fatal,
                    ErrorCode::CapabilityLimitExceeded,
                ));
            }
            caller.data_mut().http_calls += 1;
            let Some(mem) = guest_memory(&caller) else {
                return Err(trap(&mut caller.data_mut().fatal, ErrorCode::Trap));
            };
            let Some(raw) = read_guest(&caller, mem, url_ptr, url_len, MAX_URL_BYTES) else {
                return Err(trap(&mut caller.data_mut().fatal, ErrorCode::Trap));
            };
            let Ok(url) = String::from_utf8(raw) else {
                return Err(trap(
                    &mut caller.data_mut().fatal,
                    ErrorCode::CapabilityDenied,
                ));
            };
            let (Ok(out_ptr), Ok(out_cap)) = (usize::try_from(out_ptr), usize::try_from(out_cap))
            else {
                return Err(trap(&mut caller.data_mut().fatal, ErrorCode::Trap));
            };
            if out_ptr
                .checked_add(out_cap)
                .is_none_or(|end| end > mem.data_size(&caller))
            {
                return Err(trap(&mut caller.data_mut().fatal, ErrorCode::Trap));
            }
            match caller
                .data_mut()
                .bridge
                .http_get(&url, MAX_HTTP_RESPONSE_BYTES)
            {
                Ok(body) if body.len() <= out_cap => {
                    if mem.write(&mut caller, out_ptr, &body).is_err() {
                        return Err(trap(&mut caller.data_mut().fatal, ErrorCode::Trap));
                    }
                    Ok(i32::try_from(body.len()).unwrap_or(i32::MAX))
                }
                Ok(_) | Err(BridgeError::TooLarge) => Ok(-2),
                Err(BridgeError::Failed) => Ok(-1),
                Err(BridgeError::Denied(code)) => Err(trap(&mut caller.data_mut().fatal, code)),
            }
        },
    )?;
    linker.func_wrap(
        "env",
        "host_log",
        |mut caller: Caller<'_, State<B>>, level: i32, ptr: i32, len: i32| -> Result<(), Error> {
            if caller.data().logs >= MAX_LOGS_PER_CALL {
                return Ok(());
            }
            caller.data_mut().logs += 1;
            let Some(mem) = guest_memory(&caller) else {
                return Ok(());
            };
            let len = len.clamp(0, i32::try_from(MAX_LOG_BYTES).unwrap_or(512));
            if let Some(raw) = read_guest(&caller, mem, ptr, len, MAX_LOG_BYTES) {
                let level = u8::try_from(level.clamp(0, 4)).unwrap_or(2);
                caller.data_mut().bridge.log(level, &sanitize_log(&raw));
            }
            Ok(())
        },
    )?;
    Ok(linker)
}

/// Every import must be exactly `env::host_http_get` / `env::host_log` with the declared
/// signature; WASI (`wasi_snapshot_preview1`, `wasi:*`) and anything else is refused.
fn check_imports(module: &Module) -> Result<(), ErrorCode> {
    use ValType::I32;
    for imp in module.imports() {
        let ExternType::Func(ty) = imp.ty() else {
            return Err(ErrorCode::CapabilityDenied);
        };
        let ok = match (imp.module(), imp.name()) {
            ("env", "host_http_get") => {
                ty.params() == [I32, I32, I32, I32] && ty.results() == [I32]
            }
            ("env", "host_log") => ty.params() == [I32, I32, I32] && ty.results().is_empty(),
            _ => false,
        };
        if !ok {
            return Err(ErrorCode::CapabilityDenied);
        }
    }
    Ok(())
}

/// Compiles and runs `hook` of `wasm` with `input` under every limit in `cfg`.
///
/// # Errors
/// A closed [`ErrorCode`]; nothing guest-controlled is carried in the error.
#[allow(clippy::too_many_lines)]
pub fn run_plugin<B: HostBridge>(
    wasm: &[u8],
    hook: Hook,
    input: &[u8],
    cfg: &SandboxConfig,
    bridge: B,
) -> Result<RunOutput, SandboxError> {
    let fail = |code: ErrorCode, used: u64| SandboxError {
        code,
        fuel_used: used,
    };
    if wasm.len() as u64 > MAX_WASM_BYTES || input.len() > MAX_INPUT_BYTES {
        return Err(fail(ErrorCode::InvalidRequest, 0));
    }
    let engine = Engine::new(&engine_config());
    let module = Module::new(&engine, wasm).map_err(|_| fail(ErrorCode::ModuleRejected, 0))?;
    check_imports(&module).map_err(|c| fail(c, 0))?;

    let mut store = Store::new(
        &engine,
        State {
            limiter: StoreLimiter::new(cfg.max_memory_bytes),
            bridge,
            max_http_calls: cfg.max_http_calls.min(MAX_HTTP_CALLS),
            http_calls: 0,
            logs: 0,
            fatal: None,
        },
    );
    store.limiter(|s| &mut s.limiter);
    store
        .set_fuel(cfg.fuel.min(MAX_FUEL))
        .map_err(|_| fail(ErrorCode::Internal, 0))?;
    let used = |store: &Store<State<B>>| {
        cfg.fuel
            .min(MAX_FUEL)
            .saturating_sub(store.get_fuel().unwrap_or(0))
    };

    let linker = link::<B>(&engine).map_err(|_| fail(ErrorCode::Internal, 0))?;
    // `allow_start_fn(false)` already refused any start section at `Module::new`; instantiation
    // therefore never runs guest code (data/elem segments only).
    let Ok(instance) = linker.instantiate_and_start(&mut store, &module) else {
        let code = if store.data().limiter.memory_exceeded {
            ErrorCode::MemoryExceeded
        } else {
            ErrorCode::ModuleRejected
        };
        return Err(fail(code, used(&store)));
    };

    let classify = |store: &Store<State<B>>, e: &Error| -> ErrorCode {
        if let Some(code) = store.data().fatal {
            return code;
        }
        if store.data().limiter.memory_exceeded {
            return ErrorCode::MemoryExceeded;
        }
        match e.as_trap_code() {
            Some(TrapCode::OutOfFuel) => ErrorCode::FuelExhausted,
            _ => ErrorCode::Trap,
        }
    };

    let Some(mem) = instance.get_memory(&store, "memory") else {
        return Err(fail(ErrorCode::ModuleRejected, 0));
    };
    let (Ok(alloc), Ok(entry)) = (
        instance.get_typed_func::<i32, i32>(&store, "downdeck_alloc"),
        instance.get_typed_func::<(i32, i32), i64>(&store, hook.export_name()),
    ) else {
        return Err(fail(ErrorCode::ModuleRejected, 0));
    };

    let in_len = i32::try_from(input.len()).map_err(|_| fail(ErrorCode::InvalidRequest, 0))?;
    let in_ptr = alloc
        .call(&mut store, in_len)
        .map_err(|e| fail(classify(&store, &e), used(&store)))?;
    let (Ok(in_off), true) = (usize::try_from(in_ptr), in_ptr > 0) else {
        return Err(fail(ErrorCode::Trap, used(&store)));
    };
    if in_off
        .checked_add(input.len())
        .is_none_or(|end| end > mem.data_size(&store))
        || mem.write(&mut store, in_off, input).is_err()
    {
        return Err(fail(ErrorCode::Trap, used(&store)));
    }

    let packed = entry
        .call(&mut store, (in_ptr, in_len))
        .map_err(|e| fail(classify(&store, &e), used(&store)))?;
    #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
    let (out_ptr, out_len) = (
        ((packed as u64) >> 32) as usize,
        (packed as u64 & 0xFFFF_FFFF) as usize,
    );
    if out_len > MAX_OUTPUT_BYTES {
        return Err(fail(ErrorCode::OutputTooLarge, used(&store)));
    }
    if out_ptr == 0
        || out_ptr
            .checked_add(out_len)
            .is_none_or(|end| end > mem.data_size(&store))
    {
        return Err(fail(ErrorCode::Trap, used(&store)));
    }
    let mut output = vec![0u8; out_len];
    if mem.read(&store, out_ptr, &mut output).is_err() {
        return Err(fail(ErrorCode::Trap, used(&store)));
    }
    Ok(RunOutput {
        output,
        fuel_used: used(&store),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    struct Null;
    impl HostBridge for Null {
        fn http_get(&mut self, _: &str, _: usize) -> Result<Vec<u8>, BridgeError> {
            Err(BridgeError::Failed)
        }
        fn log(&mut self, _: u8, _: &str) {}
    }

    const ECHO: &str = r#"(module
      (memory (export "memory") 1)
      (global $bump (mut i32) (i32.const 1024))
      (func (export "downdeck_alloc") (param $n i32) (result i32)
        (local $p i32) (local.set $p (global.get $bump))
        (global.set $bump (i32.add (global.get $bump) (local.get $n)))
        (local.get $p))
      (func (export "downdeck_extract") (param $p i32) (param $n i32) (result i64)
        (i64.or (i64.shl (i64.extend_i32_u (local.get $p)) (i64.const 32))
                (i64.extend_i32_u (local.get $n)))))"#;

    #[test]
    fn echo_roundtrip_and_fuel_accounting() {
        let wasm = wat::parse_str(ECHO).unwrap();
        let out = run_plugin(
            &wasm,
            Hook::Extract,
            b"{\"x\":1}",
            &SandboxConfig::default(),
            Null,
        )
        .unwrap();
        assert_eq!(out.output, b"{\"x\":1}");
        assert!(out.fuel_used > 0 && out.fuel_used < 1000);
    }

    #[test]
    fn config_is_hardened() {
        // Start section must be refused at compile time.
        let wasm = wat::parse_str(
            r#"(module (func $s) (start $s) (memory (export "memory") 1)
               (func (export "downdeck_alloc") (param i32) (result i32) (i32.const 1))
               (func (export "downdeck_extract") (param i32 i32) (result i64) (i64.const 0)))"#,
        )
        .unwrap();
        let err =
            run_plugin(&wasm, Hook::Extract, b"{}", &SandboxConfig::default(), Null).unwrap_err();
        assert_eq!(err.code, ErrorCode::ModuleRejected);
    }

    #[test]
    fn clamped_caps() {
        let c = SandboxConfig::clamped(u64::MAX, u64::MAX).unwrap();
        assert_eq!(c.fuel, MAX_FUEL);
        assert_eq!(c.max_memory_bytes, MAX_MEMORY_BYTES);
        assert!(SandboxConfig::clamped(0, 1).is_none());
    }
}
