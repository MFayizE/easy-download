//! Opt-in `--bench-ui <out.json>` WebView benchmark harness (zero overhead when absent).
//!
//! Drives the real packaged WebView window over a seeded 50,000-row database and optional active
//! loopback downloads, measuring real `requestAnimationFrame` scroll frame times, live DOM row
//! count, `WindowedRowCache` eviction bound, 50-item progress flush latency, and FTS5 UI search
//! round-trips. Reports JSON back to Rust via `WebviewWindowBuilder::on_document_title_changed`
//! (zero new Tauri commands, zero CSP changes, zero network probes).

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager, Runtime};

const DONE_PREFIX: &str = "DOWNDECK_BENCH_DONE:";
const STAGE_PREFIX: &str = "DOWNDECK_BENCH_STAGE:";

static BENCH_ACTIVE: AtomicBool = AtomicBool::new(false);
static BENCH_RESULT: OnceLock<Mutex<Option<String>>> = OnceLock::new();
static BENCH_STAGE: OnceLock<Mutex<String>> = OnceLock::new();

/// Parsed opt-in benchmark CLI configuration.
#[derive(Debug, Clone)]
pub struct BenchConfig {
    pub out_path: PathBuf,
    pub hold_after_ms: u64,
}

/// Extracts `--bench-ui <path>` (and optional `--bench-hold-ms <ms>`) from CLI arguments.
#[must_use]
pub fn parse_args(args: &[OsString]) -> Option<BenchConfig> {
    let mut out_path: Option<PathBuf> = None;
    let mut hold_after_ms: u64 = 0;
    let mut i = 1usize;
    while i < args.len() {
        let a = args[i].to_string_lossy();
        if a == "--bench-ui"
            && let Some(next) = args.get(i + 1)
        {
            out_path = Some(PathBuf::from(next));
            i += 2;
            continue;
        }
        if a == "--bench-hold-ms"
            && let Some(next) = args.get(i + 1)
            && let Ok(ms) = next.to_string_lossy().parse::<u64>()
        {
            hold_after_ms = ms;
            i += 2;
            continue;
        }
        i += 1;
    }
    out_path.map(|out_path| {
        BENCH_ACTIVE.store(true, Ordering::SeqCst);
        BenchConfig {
            out_path,
            hold_after_ms,
        }
    })
}

/// Called from `WebviewWindowBuilder::on_document_title_changed`. Instant no-op unless `--bench-ui`
/// was passed on the command line.
pub fn on_document_title_changed(title: &str) {
    if !BENCH_ACTIVE.load(Ordering::Relaxed) {
        return;
    }
    if let Some(json) = title.strip_prefix(DONE_PREFIX) {
        let slot = BENCH_RESULT.get_or_init(|| Mutex::new(None));
        if let Ok(mut guard) = slot.lock() {
            *guard = Some(json.to_owned());
        }
    } else if let Some(stage) = title.strip_prefix(STAGE_PREFIX) {
        let slot = BENCH_STAGE.get_or_init(|| Mutex::new(String::new()));
        if let Ok(mut guard) = slot.lock() {
            guard.clear();
            guard.push_str(stage);
        }
    }
}

const BENCH_JS: &str = r#"(async () => {
  try {
    if (window.__downdeckBenchStarted) return;
    window.__downdeckBenchStarted = true;
    document.title = "DOWNDECK_BENCH_STAGE:boot";
    const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
    const nextFrame = () => new Promise((r) => {
      let done = false;
      const timer = setTimeout(() => { if (!done) { done = true; r(performance.now()); } }, 250);
      requestAnimationFrame((t) => { if (!done) { done = true; clearTimeout(timer); r(t); } });
    });
    const pct = (arr, p) => {
      if (!arr.length) return 0;
      const s = [...arr].sort((a, b) => a - b);
      return Number(s[Math.min(s.length - 1, Math.floor((p / 100) * s.length))].toFixed(2));
    };

    document.documentElement.dataset.benchUi = "1";
    window.__downdeckBenchFlushSamples = [];

    // 1. Wait up to 20s for daemon rows to render.
    document.title = "DOWNDECK_BENCH_STAGE:wait_grid";
    let grid = null;
    let waited = 0;
    while (waited < 20000) {
      grid = document.querySelector('.table-viewport[role="grid"]');
      const rows = grid ? grid.querySelectorAll('[role="row"]:not(.table-header)').length : 0;
      if (grid && rows >= 10) break;
      await sleep(100);
      waited += 100;
    }
    if (!grid) {
      document.title = "DOWNDECK_BENCH_DONE:" + JSON.stringify({ error: "grid not ready" });
      return;
    }
    const initRows = grid.querySelectorAll('[role="row"]:not(.table-header)').length;
    if (initRows < 10) {
      document.title = "DOWNDECK_BENCH_DONE:" + JSON.stringify({ error: "rows did not load", initRows });
      return;
    }
    await sleep(500);

    // 2. Progressive scroll across loaded/paged rows measuring real rAF deltas.
    document.title = "DOWNDECK_BENCH_STAGE:scroll";
    const frames = [];
    let maxDomRows = 0;
    let maxCacheSize = 0;
    const scrollStart = performance.now();
    let lastT = await nextFrame();
    for (let step = 0; step < 180; step++) {
      if (performance.now() - scrollStart > 12000) break;
      const sh = Math.max(0, grid.scrollHeight - grid.clientHeight);
      if (step % 2 === 0) {
        grid.scrollTop = Math.min(sh, grid.scrollTop + 420);
      } else if (grid.scrollTop >= sh - 40 && step > 30) {
        grid.scrollTop = Math.max(0, sh - 2000 - (step % 12) * 300);
      }
      const t = await nextFrame();
      const dt = t - lastT;
      lastT = t;
      if (step > 4 && dt > 0 && dt < 2000) frames.push(dt);
      const domRows = grid.querySelectorAll('[role="row"]:not(.table-header)').length;
      if (domRows > maxDomRows) maxDomRows = domRows;
      const cs = Number(grid.dataset.cacheSize || "0");
      if (cs > maxCacheSize) maxCacheSize = cs;
    }

    // Return to top for deterministic Inspector + FTS5 phase.
    grid.scrollTop = 0;
    await nextFrame();
    await sleep(150);

    // 3. Synthetic 50-item ProgressBatch flush measurement via real App.svelte cache/SvelteMap.
    document.title = "DOWNDECK_BENCH_STAGE:flush";
    const flush50 = [];
    for (let i = 0; i < 15; i++) {
      if (typeof window.__downdeckBenchRunFlush50 === "function") {
        flush50.push(window.__downdeckBenchRunFlush50());
        await nextFrame();
      } else {
        await sleep(50);
      }
    }

    // 4. Open Inspector drawer (Ctrl+I) to verify active view renders cleanly.
    document.title = "DOWNDECK_BENCH_STAGE:inspector";
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "i", ctrlKey: true, bubbles: true }));
    await sleep(250);
    await nextFrame();

    // 5. Real FTS5 search UI round-trips.
    document.title = "DOWNDECK_BENCH_STAGE:fts5";
    const queries = ["artifact-00042", "artifact-49999", "mp4", "releases.ubuntu.com", "release-v2"];
    const input = document.querySelector('input[type="search"][aria-label="Search history"]');
    const fts = [];
    if (input) {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
      for (const q of queries) {
        const daemonElBefore = document.querySelector(".search-ms")?.textContent || "";
        setter.call(input, q);
        const t0 = performance.now();
        input.dispatchEvent(new Event("input", { bubbles: true }));
        let daemonMs = null;
        let uiMs = null;
        const deadline = performance.now() + 4000;
        while (performance.now() < deadline) {
          await sleep(20);
          const el = document.querySelector(".search-ms");
          const txt = el?.textContent?.trim() || "";
          if (txt && txt !== daemonElBefore) {
            const m = txt.match(/(\d+(?:\.\d+)?)\s*ms/);
            if (m) daemonMs = Number(m[1]);
            await nextFrame();
            uiMs = Number((performance.now() - t0).toFixed(2));
            break;
          }
        }
        fts.push({ query: q, daemon_elapsed_ms: daemonMs, ui_total_with_debounce_ms: uiMs });
        setter.call(input, "");
        input.dispatchEvent(new Event("input", { bubbles: true }));
        await sleep(180);
      }
    }

    const daemonVals = fts.map((x) => x.daemon_elapsed_ms).filter((v) => typeof v === "number");
    const uiVals = fts.map((x) => x.ui_total_with_debounce_ms).filter((v) => typeof v === "number");
    const over33 = frames.filter((f) => f > 33.33).length;

    const result = {
      total_rows_aria: Number(grid.getAttribute("aria-rowcount") || "0"),
      loaded_rows_after_scroll: Number(grid.dataset.cacheSize || "0"),
      frame_count: frames.length,
      frame_ms_p50: pct(frames, 50),
      frame_ms_p95: pct(frames, 95),
      frame_ms_max: frames.length ? Number(Math.max(...frames).toFixed(2)) : 0,
      pct_frames_over_33ms: frames.length ? Number(((over33 * 100) / frames.length).toFixed(2)) : 0,
      max_live_dom_rows: maxDomRows,
      max_cached_row_map_size: maxCacheSize,
      batch_50_flush_ms_p95: flush50.length ? pct(flush50, 95) : null,
      live_flush_samples: (window.__downdeckBenchFlushSamples || []).length,
      live_flush_ms_p95: (window.__downdeckBenchFlushSamples || []).length
        ? pct(window.__downdeckBenchFlushSamples, 95)
        : null,
      fts_queries: fts,
      fts_daemon_ms_p95: daemonVals.length ? pct(daemonVals, 95) : null,
      fts_ui_ms_p95_with_120ms_debounce: uiVals.length ? pct(uiVals, 95) : null,
    };
    document.title = "DOWNDECK_BENCH_DONE:" + JSON.stringify(result);
  } catch (err) {
    document.title = "DOWNDECK_BENCH_DONE:" + JSON.stringify({ error: String(err) });
  }
})();"#;

/// Spawns the background opt-in benchmark runner once the main window is up.
pub fn spawn<R: Runtime>(app: AppHandle<R>, cfg: BenchConfig) {
    std::thread::spawn(move || {
        // Wait for initial WebView2 load & daemon connection, then inject once.
        std::thread::sleep(Duration::from_millis(2000));
        let Some(window) = app.get_webview_window(crate::window::MAIN_LABEL) else {
            let _ = std::fs::write(&cfg.out_path, r#"{"error":"main window missing"}"#);
            app.exit(1);
            return;
        };
        let _ = window.eval(BENCH_JS);

        let deadline = Instant::now() + Duration::from_secs(60);
        let mut eval_count = 1u8;
        let mut last_eval = Instant::now();
        let payload = loop {
            if let Some(slot) = BENCH_RESULT.get()
                && let Ok(guard) = slot.lock()
                && let Some(json) = guard.as_ref()
            {
                break json.clone();
            }
            let saw_stage = BENCH_STAGE
                .get()
                .and_then(|s| s.lock().ok().map(|g| !g.is_empty()))
                .unwrap_or(false);
            if !saw_stage && eval_count < 3 && last_eval.elapsed() >= Duration::from_secs(3) {
                let _ = window.eval(BENCH_JS);
                eval_count += 1;
                last_eval = Instant::now();
            }
            if Instant::now() > deadline {
                let last_stage = BENCH_STAGE
                    .get()
                    .and_then(|s| s.lock().ok().map(|g| g.clone()))
                    .unwrap_or_default();
                break format!(
                    r#"{{"error":"bench timeout","last_stage":{}}}"#,
                    serde_json::to_string(&last_stage).unwrap_or_else(|_| "\"\"".to_owned())
                );
            }
            std::thread::sleep(Duration::from_millis(100));
        };

        let _ = std::fs::write(&cfg.out_path, &payload);
        println!("{payload}");
        if cfg.hold_after_ms > 0 {
            std::thread::sleep(Duration::from_millis(cfg.hold_after_ms));
        }
        app.exit(0);
    });
}
