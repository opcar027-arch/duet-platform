# DUET v2.0 — Performance Benchmark Report

Measured with **Fast Anything v4.0.1** (`fast-anything resources`, `fast-anything size`) alongside `duet-platform/tests/bench.mjs` and Linux `/proc/<pid>/status` sampling.

---

## 1. Optimization Applied

During baseline profiling of `duet-server`, REST meeting creation (`POST /api/meetings`) averaged `7.180 ms` even in `--release` builds due to SQLite defaulting to `PRAGMA synchronous = FULL` in WAL mode (forcing an `fsync` per write transaction).

In `backend/crates/duet-server/src/db.rs` (`Database::open`), we configured WAL-safe performance PRAGMAs:
- `PRAGMA journal_mode = WAL;`
- `PRAGMA synchronous = NORMAL;` (SQLite-recommended WAL durability setting)
- `PRAGMA temp_store = MEMORY;`
- `PRAGMA cache_size = -16000;` (16 MiB page cache)
- `PRAGMA busy_timeout = 5000;`

All functionality and automated E2E tests were re-verified after optimization with zero regressions.

---

## 2. Fast Anything Resource & Latency Comparison

Workload (`DUET_DETERMINISTIC=1 node bench.mjs` under `fast-anything resources --runs 3 --details`):
Boot server → health check → guest JWT auth → 40 REST `POST /api/meetings` inserts → 50 Blood Core FFI `/api/audio/analyze` PCM16 DSP frames (320 samples each) → 100 WebSocket `/ws/global` ping/pong RTTs.

| Metric | Debug Baseline (`target/debug`) | Release Pre-Optimization | Release Post-SQLite Opt | Improvement (Debug → Final) |
|---|---|---|---|---|
| **Fast Anything Median Elapsed Time** | `578.1 ms` (`0.617s, 0.577s, 0.578s`) | `540.4 ms` (`0.553s, 0.531s, 0.540s`) | **`269.7 ms`** (`0.274s, 0.260s, 0.270s`) | **-53.3%** |
| **Fast Anything Median CPU Time (`wait4`)** | `0.4362 s` (`0.437s, 0.436s, 0.432s`) | `0.3843 s` (`0.394s, 0.384s, 0.378s`) | **`0.3651 s`** (`0.367s, 0.355s, 0.365s`) | **-16.3%** |
| **Fast Anything Write I/O (median)** | `917,504 B` | `917,504 B` | **`712,704 B`** | **-22.3%** |
| **Poll-Loop Startup (`bench.mjs`, 20ms step)** | `105.55 ms` | `105.98 ms` | **`64.75 ms`** | **-38.7%** |
| **Cold Startup (`5ms` probe) & RSS (`VmRSS`/`VmHWM`)** | `34.40 ms` / `18,448 kB` (`18.0 MiB`) | — | **`33.80 ms` / `9,360 kB` (`9.1 MiB`)** | **-49.3% RSS** |
| **REST Create Meeting Avg / P95** | `7.334 ms` / `8.466 ms` | `7.180 ms` / `9.051 ms` | **`1.490 ms` / `3.285 ms`** | **-79.7% avg / -61.2% p95** |
| **Blood Core FFI PCM16 DSP Avg / P95** | `1.482 ms` / `2.051 ms` | `1.084 ms` / `1.956 ms` | **`1.032 ms` / `1.325 ms`** | **-30.4% avg / -35.4% p95** |
| **WebSocket Ping RTT Avg / P95** | `0.207 ms` / `0.406 ms` | `0.119 ms` / `0.266 ms` | **`0.105 ms` / `0.247 ms`** | **-49.3% avg / -39.2% p95** |

---

## 3. Binary & APK Size Audit (`fast-anything size`)

| Artifact | Size (Bytes) | Human Size | Notes |
|---|---|---|---|
| `backend/target/debug/duet-server` | `219,540,032` | `209.4 MiB` | Unoptimized debug baseline |
| `backend/target/release/duet-server` | **`20,729,216`** | **`19.8 MiB`** | **-90.56% (-198,810,816 B)** vs debug |
| `android/app/build/outputs/apk/release/app-release.apk` | **`1,225,328`** | **`1.2 MiB`** | Includes dual-ABI `libduet_native.so` (`arm64-v8a` 581 KB + `x86_64` 560 KB), DEX (35 KB), resources & web UI bundle |
| `duet-backup/Duet-ls9wdr.apk` (Original v1.1) | `25,167` | `24.6 KiB` | Minimal WebView wrapper with 9 DEX classes |
