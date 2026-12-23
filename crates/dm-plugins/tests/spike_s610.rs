//! Spikes S6.10 / S6.11 (measurements, not gates):
//! `cargo test --release -p dm-plugins --test spike_s610 -- --ignored --nocapture --test-threads=1`
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use common::{ALLOC, Env, MockFetcher, SEED, supervisor, wasm};
use dm_plugins::proto::{DEFAULT_FUEL, Hook};
use dm_plugins::sandbox::{BridgeError, HostBridge, SandboxConfig, run_plugin};

struct NullBridge;
impl HostBridge for NullBridge {
    fn http_get(&mut self, _: &str, _: usize) -> Result<Vec<u8>, BridgeError> {
        Err(BridgeError::Failed)
    }
    fn log(&mut self, _: u8, _: &str) {}
}

fn summary(label: &str, mut samples: Vec<Duration>) {
    samples.sort();
    let n = samples.len();
    println!(
        "{label}: n={n} min={:?} median={:?} max={:?}",
        samples[0],
        samples[n / 2],
        samples[n - 1]
    );
}

fn looping() -> String {
    format!(
        r#"(module (memory (export "memory") 1) {ALLOC}
           (func (export "downdeck_extract") (param i32 i32) (result i64) (loop (br 0)) (i64.const 0)))"#
    )
}

#[test]
#[ignore = "measurement"]
fn fuel_trap_time_at_the_default_budget() {
    let w = wasm(&looping());
    let mut s = Vec::new();
    for _ in 0..10 {
        let t = Instant::now();
        let e = run_plugin(
            &w,
            Hook::Extract,
            b"{}",
            &SandboxConfig::default(),
            NullBridge,
        )
        .unwrap_err();
        s.push(t.elapsed());
        assert!(e.fuel_used >= DEFAULT_FUEL - 1000);
    }
    summary("fuel trap (compile + 50M fuel, in-process)", s);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "measurement"]
async fn cold_invocation_and_watchdog_latency() {
    let env = Env::new();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/plugins/example-post-hook");
    let (p, _) = env.registry.preview(&dir, false).unwrap();
    env.registry
        .install(&dir, false, &p.manifest.wasm_sha256)
        .unwrap();
    let (fetcher, _) = MockFetcher::new(b"");
    let sup = supervisor(fetcher);
    let mut s = Vec::new();
    for _ in 0..20 {
        let t = Instant::now();
        let v = env
            .registry
            .verify_for_invoke("example-post-hook", Hook::PostHook)
            .unwrap();
        sup.invoke(&v, Hook::PostHook, r#"{"category":"archive"}"#.into())
            .await
            .unwrap();
        s.push(t.elapsed());
    }
    summary("cold invocation (verify + spawn + compile + run + reap)", s);

    let bomb = env.install("time-bomb", &looping(), Hook::Extract, &[], Some(SEED));
    let pid = Arc::new(AtomicU32::new(0));
    let pid2 = Arc::clone(&pid);
    let (fetcher, _) = MockFetcher::new(b"");
    let budget = Duration::from_millis(150);
    let sup = supervisor(fetcher)
        .with_fuel(500_000_000)
        .with_watchdog(budget)
        .with_spawn_observer(Arc::new(move |p| pid2.store(p, Ordering::SeqCst)));
    let mut s = Vec::new();
    for _ in 0..10 {
        let t = Instant::now();
        let r = sup.invoke(&bomb, Hook::Extract, "{}".into()).await;
        s.push(t.elapsed().saturating_sub(budget));
        println!("  outcome: {r:?}");
    }
    summary(
        "watchdog overshoot past the 150 ms deadline (kill + reap)",
        s,
    );
}

/// Writes two modules for the out-of-process peak working-set measurement: one returns at once,
/// one grows to the 32 MiB cap and touches every byte.
#[test]
#[ignore = "measurement"]
fn dump_memory_modules() {
    let Some(dir) = std::env::var_os("DOWNDECK_SPIKE_DUMP") else {
        return;
    };
    let module = |body: &str| {
        wasm(&format!(
            r#"(module (memory (export "memory") 1) {ALLOC}
               (func (export "downdeck_extract") (param i32 i32) (result i64) {body}))"#
        ))
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::write(dir.join("idle.wasm"), module("(i64.const 274877906944)")).unwrap();
    std::fs::write(
        dir.join("bomb.wasm"),
        module(
            "(drop (memory.grow (i32.const 511)))
             (memory.fill (i32.const 0) (i32.const 1) (i32.const 33554432))
             (i64.const 274877906944)",
        ),
    )
    .unwrap();
}
