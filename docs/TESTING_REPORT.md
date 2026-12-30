# DUET v2.0 — Testing & Verification Report

All test suites were executed directly in the development environment against the final upgraded codebase (Blood Core `blood-core`, Rust backend `duet-server`, frontend `web/`, Rust JNI `native-android`, and Android `app.duet.calls` v2.0).

---

## 1. Automated Test Suites Summary

| Suite | Command | Scope | Result |
|---|---|---|---|
| **Blood Core Unit & FFI Tests** | `blood test` (`blood 0.0.28`) | Rate limiter (`ratelimit.ShardedKeyedLimiter`), PCM16 RMS/Peak/VAD, Meeting ID formatting | **3 passed, 0 failed** |
| **Rust FFI & Workspace Tests** | `cargo test --workspace` | `duet-blood-ffi` (`audio_metrics_and_meeting_id_ffi`, `rate_limiter_ffi_works_across_threads`) | **2 passed, 0 failed** |
| **Android Unit Tests** | `gradle testDebugUnitTest --rerun-tasks` | `DuetBridgeTest.meetingIdNormalizationWorks` | **1 passed, 0 failed** |
| **Multi-Client Chrome WebRTC E2E** | `node tests/e2e_test.mjs` | 3 independent headless Google Chrome 158 instances against `target/release/duet-server` | **14/14 workflow checks passed** |
| **APK Verification** | `craft-anything-cli --deep android-package-show` + `aapt2 dump badging` | Manifest, permissions, native `.so` ABIs, DEX checksums, v2 APK signature | **0 warnings, DEX & digest valid** |

---

## 2. E2E Video Conferencing Workflow Verification (12+ Workflows)

Executed with 3 independent headless Google Chrome clients (`Alice Host`, `Bob Guest`, `Carol Guest`) using `--use-fake-ui-for-media-stream`, `--use-fake-device-for-media-stream`, and desktop screen capture enabled, connected over real HTTP/REST, `/ws/global`, `/ws/meeting`, and Rust `webrtc-rs` SFU (`target/release/duet-server`):

| Workflow | Assertion Verified | Result |
|---|---|---|
| **0. Backend Startup & Blood Core** | `/api/health` reports `status="ok"`, `version="2.0.0"`, `blood_core=true` | **PASS** |
| **1. Launch Application & Auth** | 3 Chrome clients register (`Argon2id` + JWT) and connect to `/ws/global` | **PASS** |
| **1b. Contacts & Team Chat** | Contact directory lookup/add + real-time Team Chat delivery across clients | **PASS** |
| **2. Create a Meeting** | Host creates instant SFU meeting with Meeting ID (`xxx-xxx-xxxx`) and joins | **PASS** |
| **3. Join from Another Device & Waiting Room** | Guest1 enters Waiting Room; Host admits via Participants panel | **PASS** |
| **4. Camera & Bidirectional SFU Video** | Remote unmuted `<video>` elements render across SFU with `videoWidth > 0` (`video/VP8`) | **PASS** |
| **5. Microphone & Mute Sync** | Audio forwarding (`audio/opus`) + mute toggle synchronized (`🔇` badge) | **PASS** |
| **6. Screen Sharing** | Host shares screen slot (`source=screen`, mid `2`); SFU forwards and pins `(Screen)` tile on Guest1 | **PASS** |
| **7. Meeting Chat, File Share, Raise Hand & Reactions** | In-meeting chat text, multipart `agenda.txt` file upload/download, `✋` Raise Hand, and `👏` emoji reaction | **PASS** |
| **8. Multiple Participants (3-Way SFU)** | Carol (3rd independent Chrome) joins via Waiting Room → 3 simultaneous participant tiles & SFU streams | **PASS** |
| **9. Participant Permissions** | Host triggers `Mute All`, `Lock Meeting` (`#mtgLockedBadge`), and `Kick` on Carol (Carol cleanly ejected) | **PASS** |
| **10 & 11. Network Interruption & Reconnection** | Guest1 closes WebSocket mid-call inside locked meeting → automatically reconnects WS & SFU `RTCPeerConnection` (`connected`) via `admitted_peers` + `Sendonly` transceiver fallback | **PASS** |
| **12. Meeting Termination (End for Everyone)** | Host clicks `End All` → all active participants exit `#meetingRoom` cleanly | **PASS** |
| **12b. Consent Recording & Dark/Light Theme** | Recording consent banner shown to Guest1, `MediaRecorder` WebM uploaded to `/api/recordings/upload`, listed in Recordings tab, Dark → Light theme toggled | **PASS** |

---

## 3. Environment Scope Note

- **On-device Android APK instrumentation tests** were not executed because this headless remote Linux VM has no physical Android device or KVM-backed Android emulator. Android APK correctness was verified via Gradle JVM unit tests (`DuetBridgeTest`), `aapt2 dump badging`, `craft-anything-cli --deep android-package-show` (`classes.dex` checksum & v2 signature verification), dual-ABI NDK `libduet_native.so` packaging checks, and serving the exact shared `web/` UI bundle through real multi-client Chromium WebRTC sessions.
