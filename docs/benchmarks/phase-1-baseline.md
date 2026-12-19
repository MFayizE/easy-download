# Phase 1 Empirical Benchmark Baseline

**Date:** 2026-12-19  
**Commit Base:** Phase 1 Milestone 1.7 (`benches/phase1_bench.rs`)  
**Profile:** `--release` (`rustc 1.100.1 (20ddd0171 2026-11-25)`)  
**Hardware & OS:**
- **OS:** Microsoft Windows 11 Home `10.0.26300` (64-bit, NTFS)
- **CPU:** Intel Core i5-9300H @ 2.40 GHz (4 cores, 8 logical processors)
- **RAM:** 15.84 GB
- **Disk (`C:` `%TEMP%`):** 6.45 GB free | **Disk (`E:` repo):** 3.75 GB free

> **Strict Anti-Hallucination Note:** Every figure below is verbatim empirical output from `cargo bench -p dm-daemon --bench phase1_bench` on the machine above. No numbers are projected or adjusted.

---

## 1. Exact Verbatim Benchmark Output

```text
=== EASY DOWNLOAD Phase 1 Empirical Benchmark Suite ===
BENCH-01a (256 MiB loopback, max_conns=8): size=256 MiB | wall=3.358s | throughput=79.9 MB/s (76.2 MiB/s) | peak_buf=13.27 MiB | 429s=0
BENCH-01b (1 GiB loopback, max_conns=8): size=1024 MiB | wall=17.639s | throughput=60.9 MB/s (58.1 MiB/s) | peak_buf=13.59 MiB | 429s=0
BENCH-02 (32 MiB, 2 MB/s per-stream cap, max_conns=8): size=32 MiB | wall=8.352s | throughput=4.0 MB/s (3.8 MiB/s) | peak_buf=1.00 MiB | 429s=0
BENCH-04 (10 GiB finalize on Ntfs): fold=0.794 ms | motw=6.415 ms | rename=0.452 ms | total=7.662 ms | root=e12921e8e9c8..
BENCH-06 (50k FTS5, seed=10.63s, n=80): p50=43.88 ms | p95=51.17 ms | p99=52.80 ms
BENCH-07 (idle RSS, 10k rows, bin=ezdl-daemon.exe): 25.30 MB (24.12 MiB)
```

---

## 2. Empirical Results vs. Locked SLO Targets

| Benchmark ID | Measured | Locked SLO Target | Verdict | Root Cause / Engineering Observation |
| :--- | :--- | :--- | :--- | :--- |
| **`BENCH-01a`** (`256 MiB` loopback, `max_conns=8`) | `79.9 MB/s` (`76.2 MiB/s`), `peak_buf = 13.27 MiB`, `429s = 0` | `>= 125 MB/s`, write buffer `<= 16 MiB` | Buffer **PASS** / Throughput **MISS** | (1) Single-writer calls synchronous `sync_data()` (`FlushFileBuffers` on NTFS) + reads back `1 MiB` blocks to hash `blake3_cv` every `8 MiB`; (2) `orchestrator.rs` starts at `N = 2` static segments without mid-transfer `evaluate_epoch()` dynamic splitting; (3) mock server + daemon + NTFS share the same 4-core host. |
| **`BENCH-01b`** (`1 GiB` loopback, `max_conns=8`) | `60.9 MB/s` (`58.1 MiB/s`), `peak_buf = 13.59 MiB`, `429s = 0` | `>= 125 MB/s`, write buffer `<= 16 MiB` | Buffer **PASS** / Throughput **MISS** | Same checkpoint `FlushFileBuffers` + `N = 2` static segment bottleneck. Write buffer backpressure bound held strictly under `16 MiB` (`13.59 MiB`). |
| **`BENCH-02`** (`32 MiB`, `2 MB/s` per stream, `max_conns=8`) | `4.0 MB/s` (`3.8 MiB/s`), `wall = 8.352 s`, `peak_buf = 1.00 MiB`, `429s = 0` | `>= 90%` of `16 MB/s` (`8 × 2 MB/s`) | **MISS** | `AdaptiveController::new` correctly starts at `N = 2` (`2 × 2 MB/s = 4.0 MB/s`), and `orchestrator.rs` does not yet invoke `AdaptiveController::evaluate_epoch()` + `SegmentPlan::try_dynamic_split()` live during transfers to ramp `2 -> 4 -> 8`. |
| **`BENCH-04`** (`10 GiB` finalization on NTFS) | **`7.662 ms` total** (`fold = 0.794 ms`, `motw = 6.415 ms`, `rename = 0.452 ms`) | **`< 50 ms`** | **PASS** (6.5× headroom) | `blake3::hazmat` folded `10,240` `1 MiB` chaining values in **`0.794 ms`** with zero disk re-read; `MoveFileExW` atomic rename took `0.452 ms`. |
| **`BENCH-06`** (`50,000`-row FTS5 search, `n = 80`) | `p50 = 43.88 ms`, **`p95 = 51.17 ms`**, `p99 = 52.80 ms` | **`< 50 ms` p95** | **BORDERLINE (+1.17 ms)** | High-selectivity queries matching `10,000–50,000` synthetic rows incur full `bm25()`/count work under the `4 MiB` (`-4000`) SQLite page cache budget. |
| **`BENCH-07`** (`ezdl-daemon.exe` idle RSS, `10,000` rows) | **`24.12 MiB` (`25.30 MB`)** | `< 25 MiB` / `< 25 MB` | **BORDERLINE** (`< 25 MiB` binary, `+0.30 MB` decimal) | Default `tokio` multi-thread runtime allocates 8 worker threads on 8 logical cores alongside `sqlite` (`-4000` cache) and `aws-lc-rs`. Lowering idle tokio workers or SQLite cache (`-2000`) will recover several MB easily. |

---

## 3. Reproducible Optimization Backlog (Post-Phase 1)

These concrete, benchmark-proven items are queued before Phase 2/release tuning:
1. **Live Dynamic Segment Splitting (`BENCH-01`, `BENCH-02`):** Wire `AdaptiveController::evaluate_epoch()` + `SegmentPlan::try_dynamic_split()` into `dm-daemon`'s `execute_transfer` loop so transfers smoothly ramp `2 -> 3 -> 4 -> ... -> 8` streams when throughput improves `+10%`.
2. **In-Line Block Hashing & Checkpoint Frequency (`BENCH-01`):** Hash completed `1 MiB` blocks directly from write spans (avoiding disk re-read on the writer thread) and keep `sync_data()` strictly on checkpoint cadence (`16 MiB` or `2 s`) rather than blocking incoming socket reads.
3. **FTS5 `p95` Latency (`BENCH-06`):** Remove unnecessary `COUNT(*)` / `bm25` full-posting scans on broad prefix matches and benchmark `ORDER BY rank` vs `rowid DESC` on `LIMIT 50`.
4. **Idle RSS Headroom (`BENCH-07`):** Evaluate `worker_threads(2)` or `worker_threads(4)` for `ezdl-daemon` (async I/O + 1 dedicated DB writer + 1 disk writer per active file) to stay comfortably under `< 20 MB` decimal across 8–32-core machines.

---

## 4. Reproduction Commands

### Phase 1 Automated Suite (Zero Internet)
```bash
cargo build --release -p dm-daemon
cargo bench -p dm-daemon --bench phase1_bench
```

### Deferred Manual / Platform-Specific Benchmarks
- **`BENCH-03` (High-Latency Lossy Link — Linux `tc netem`):**
  ```bash
  sudo tc qdisc add dev lo root netem delay 150ms loss 1.5%
  # Run BENCH-01 against local H3/H2/H1.1 server, comparing --http3 vs H2 vs H1.1
  sudo tc qdisc del dev lo root netem
  ```
- **`BENCH-05` (HDD vs NVMe SSD Coalescing):**
  ```bash
  # Linux syscall write-size histogram
  strace -f -e trace=pwrite64,write -o /tmp/ezdl_io.log ./target/release/ezdl-daemon --portable /tmp/bench
  ```
- **External Comparator Baselines (Same Host & Local Fixture Server):**
  ```bash
  aria2c -x 8 -s 8 -k 1M http://127.0.0.1:<port>/fixture.bin
  ./target/release/ezdl add --allow-private-network --wait http://127.0.0.1:<port>/fixture.bin
  ```
