# Blood Language Technical Evaluation for DUET

## 1. Identification
- **Selected Implementation**: **Blood (`anomalyco/blood`)** — open-source, MIT-licensed systems programming language developed by Anomaly (OpenCode team), released Dec 2026 (`https://github.com/anomalyco/blood`, `https://blood-lang.org`).
- *(Disambiguation: Distinct from `jkindrix/blood`, a separate one-person research compiler with algebraic effects/generational references.)*

## 2. Environment Verification Results
| Criterion | Verification Finding |
|---|---|
| **Compiler Availability** | **Verified (`blood 0.0.28`, `#de7e0ab5`)** installed via `https://blood-lang.org/install.sh` at `~/.blood/bin/blood`. |
| **Toolchain & Probes** | `blood new`, `blood check`, `blood lint`, and `blood test` executed and passed on Linux x86_64. |
| **Official Documentation** | Complete in-repo docs (`README.md`, `docs/targets.md`, `docs/guide/ffi.md`, `.github/SECURITY.md`, `examples/c-host/`). |
| **Runtime Requirements** | Native Linux x86_64 requires glibc 2.27+ and Clang 16+ (VM has Clang 18.1.3). No VM/GC runtime; compiles to native machine code / staticlib / cdylib / WASM. |
| **Android Compatibility** | `android-arm64` (`aarch64-unknown-linux-android28`) supports `exe`, `cdylib`, `dylib`, `ir` (**no `staticlib`**, no `android-x86_64` profile, requires Android NDK API 28+ and `ANDROID_NDK_HOME`). |
| **Library Ecosystem** | Rich first-party packages (`pkg/ratelimit`, `pkg/audio`, `pkg/jni`, `pkg/bsqlite`, `pkg/http`, `std/compress`, `std/ws`), **but** early pre-alpha (`0.0.28`), no backward-compatibility guarantee before 1.0. |
| **Security Caveats** | Per `SECURITY.md`: *"Blood is early pre-alpha... The ownership checker has known gaps. The cryptography and TLS are unaudited. Do not use them in production."* |
| **Rust Interoperability** | **Verified**: `blood build --release --emit staticlib --emit-header <name>.h -o lib<name>.a` emits C11 headers and links cleanly into Rust via `build.rs` (`cargo:rustc-link-lib=static=...`). Trap state is isolated per-thread (`blood_last_trap_code()`). |

## 3. Architectural Decision: Where Blood Adds Real Value vs. Where Rust Is Required

### Where Rust Is Used (Primary Systems & Security Core)
- **WebRTC SFU / Media Engine (`webrtc-rs` / `str0m` or `webrtc`)**, **DTLS/SRTP**, **TLS/HTTPS**, **JWT/Argon2/HMAC Authentication**, **WebSocket Signaling (`axum` + `tokio`)**, **SQLite persistence (`sqlx`/`rusqlite`)**, **Android JNI cryptographic & compression utilities (`libduet_native.so`)**.
- Reason: Audited cryptography (`ring`/`rustls`/`argon2`), mature async I/O (`tokio`), mature WebRTC crates, and full multi-ABI Android support (`arm64-v8a` + `x86_64`).

### Where Blood Is Adopted (Targeted, Verified, Non-Crypto Modules)
1. **Backend Signaling Rate Limiter & Telemetry Kernel (`backend/blood-ratelimit`)**:
   - Uses Blood's zero-`unsafe`, 128-bit exact rational GCRA token-bucket rate limiter (`pkg/ratelimit` / `Limiter` + `AtomicLimiter` / sharded key tracking) & zero-allocation audio/call quality metrics (`AudioFrameStats` / VAD energy envelope scoring).
   - Compiled to a native Linux `staticlib` (`libduet_blood_core.a`) with generated C11 header (`duet_blood_core.h`), linked directly into the Rust backend via `build.rs`, and verified with both `blood test` (property-based + unit tests) and Rust FFI integration tests!
2. **Android Compatibility Verification**:
   - Verified via `ANDROID_NDK_HOME=/opt/android-sdk/ndk/29.0.14206865`: `blood build --release --target android-arm64 --emit cdylib -o dist/libduet_blood_arm64.so` **succeeded cleanly**!
   - However, because Blood lacks `staticlib` and `x86_64-linux-android` targets on Android and is pre-alpha for untrusted network/crypto boundaries, Rust (`aarch64-linux-android` + `x86_64-linux-android`) handles Android native JNI (`libduet_native.so`), while Blood powers the Linux x86_64 backend's GCRA rate limiter and audio DSP telemetry kernel (`libduet_blood.a`).
