# DUET v2.0.2 — Testing & Verification Report

All automated test suites ran against the final v2.0.2 codebase (`blood-core`, `duet-server`, `web/`, `native-android`, and `app.duet.calls.v2` `versionCode 22` / `versionName 2.0.2`).

---

## 1. Automated Test Suites Summary

| Suite | Command | Scope | Result |
|---|---|---|---|
| **Blood Core Unit & FFI Tests** | `blood test` (`blood 0.0.28`) | Rate limiter (`ratelimit.ShardedKeyedLimiter`), PCM16 RMS/Peak/VAD, Meeting ID formatting | **3 passed, 0 failed** |
| **Rust FFI & Backend Tests** | `cargo test --workspace` | `duet-blood-ffi` (2 tests) + `duet-server` Google OIDC RS256 JWKS verification, account creation/linking, HTTP routes & live JWKS check (3 tests) | **5 passed, 0 failed** |
| **Android Unit Tests** | `gradle clean testDebugUnitTest assembleDebug assembleRelease` | `DuetBridgeTest.meetingIdNormalizationWorks` | **1 passed, 0 failed** |
| **Google OAuth UI & Security E2E** | `node tests/google_auth_e2e.mjs` | Live JWKS forged-token rejection (`401`), `access_denied` cancellation, offline Google login UI check, email registration + logout | **4 passed, 0 failed** |
| **Multi-Client Chrome WebRTC E2E** | `node tests/e2e_test.mjs` | 3 independent headless Chrome instances against `target/release/duet-server` | **14/14 workflow checks passed** |
| **APK Verification** | `apksigner verify --verbose --print-certs` + `craft-anything-cli --deep android-package-show` + `aapt2 dump badging` | `app.duet.calls.v2` (`versionCode 22`, `versionName 2.0.2`), `v2` & `v3` signatures (`CN=DUET 2.0 Release, O=DUET, C=IN`), native ABIs (`arm64-v8a`, `x86_64`), DEX checksum | **0 warnings, v2 & v3 verified** |

---

## 2. Google Sign-In Test Coverage & Production Status

- **Status**: **Awaiting production configuration** — Google Cloud OAuth credentials (`DUET_GOOGLE_CLIENT_ID`, `DUET_GOOGLE_CLIENT_SECRET`, Google Cloud Console Android OAuth client for `app.duet.calls.v2`) and a public HTTPS backend deployment (`DUET_PUBLIC_URL`) are not yet configured. **Live end-to-end Google user login is not operational until those credentials and public HTTPS hosting are provisioned.**
- **Verified Code & Cryptographic Checks**:
  1. New Google user provisioning (`auth_provider = 'google'`, non-Argon2 password sentinel so no Google password is stored).
  2. Returning Google user login (`google_sub` lookup preserves user ID & PMI, refreshes `avatar_url`).
  3. Email/password account linking (`auth_provider = 'linked'` only when `email_verified == true`, keeping local password functional).
  4. Cancelled OAuth (`GET /api/auth/google/callback?error=access_denied`) renders cancellation state cleanly without issuing a session.
  5. Invalid (`401`) and expired (`401`) ID tokens rejected cryptographically, including forged token rejection against live `https://www.googleapis.com/oauth2/v3/certs`.
  6. Offline / unreachable JWKS endpoint fails closed (`HTTP 503`); Chrome UI displays offline error cleanly.
  7. Guest login, email/password login, email registration, and logout remain fully functional.

---

## 3. Core Video Conferencing Workflows (3 Independent Chrome Clients)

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
| **10 & 11. Network Interruption & Reconnection** | Guest1 closes WebSocket mid-call inside locked meeting → automatically reconnects WS & SFU `RTCPeerConnection` (`connected`) | **PASS** |
| **12. Meeting Termination (End for Everyone)** | Host clicks `End All` → all active participants exit `#meetingRoom` cleanly | **PASS** |
| **12b. Consent Recording & Dark/Light Theme** | Recording consent banner shown to Guest1, `MediaRecorder` WebM uploaded to `/api/recordings/upload`, listed in Recordings tab, Dark → Light theme toggled | **PASS** |

---

## 4. Environment Scope Note

- On-device Android instrumentation tests and real-device Google Credential Manager sign-in were not executed because this headless Linux VM has no physical Android device or KVM-backed Android emulator.
