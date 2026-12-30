# DUET Platform — Completed & Pending Features

## Completed Features (Verified & Working)

### 1. Architecture, Tooling & Multi-Language Stack
- **Original APK Audit & Preservation**: Backed up `Duet-ls9wdr.apk` (`app.duet.calls` v1.1) and documented full manifest, DEX, asset, and permission audit.
- **Craft Anything (`craft-anything-cli` 0.8.0)**: Built from source, verified via `doctor`, registered in Antigravity MCP config, and used for deep APK inspection (`core_target_triage`, `android_package_show`) comparing v1.1 vs v2.0.
- **Fast Anything (`@el4cteo/fast-anything` 4.0.1)**: Installed with Node `v24.24.0`, verified via `doctor` and `demo memory`, registered in Antigravity MCP config, and used for backend resource/latency profiling.
- **Blood Core (`blood 0.0.28`, `blood-core`)**: Evaluated (`BLOOD_EVALUATION.md`) and adopted where appropriate — compiled to `libduet_blood.a` (`staticlib` + C11 header `duet_blood.h`) and linked into Rust via `duet-blood-ffi`, providing:
  - Sharded 128-bit GCRA rate limiting (`duet_blood_rl_*`)
  - Zero-allocation PCM16 RMS/Peak/VAD audio telemetry (`duet_blood_audio_metrics`)
  - Canonical Meeting ID normalization (`duet_blood_format_meeting_id`)
  - Verified `android-arm64` `cdylib` cross-compilation (`libduet_blood_arm64.so`)
- **Rust Android JNI (`native-android`, `libduet_native.so`)**: Cross-compiled with NDK 29 for `arm64-v8a` and `x86_64`, accelerating bounded raw-Deflate/Base64 `duet1.` invite pack/open and Meeting ID normalization.

### 2. Real-Time Backend (`backend/crates/duet-server`)
- **WebRTC SFU (`webrtc-rs` v0.12)**: Multi-participant RTP forwarding (`TrackLocalStaticRTP`), automatic RTCP PLI keyframe requests, trickle ICE, glare-free pre-allocated transceiver negotiation.
- **Auth & User Profiles**: Argon2id password hashing, HS256 JWT sessions, quick guest sessions, SQLite WAL persistence, customizable status (`available`, `in_meeting`, `dnd`).
- **ICE / STUN / TURN**: Server-side ephemeral RFC 5766 TURN REST credential generation (`HMAC-SHA1`), never exposing shared TURN secrets to frontend code.
- **Meetings & Scheduling**: Instant meetings, Personal Meeting ID (PMI), scheduled meetings with passcodes, waiting room, mute-on-entry, host-only screen share, recording policy, `.ics` export, and call history.
- **Waiting Room & Host Controls**: Real-time waiting queue (`Admit`, `Admit All`, `Deny`), `Mute`, `Mute All`, `Stop Camera`, `Promote/Demote Co-host`, `Lock/Unlock Meeting`, `Toggle Waiting Room`, `Kick Participant`, `End Meeting for Everyone`.
- **Collaboration & Persistence**: Persistent Team Chat channels & 1:1 DMs (`/ws/global`), in-meeting Everyone/Direct chat, multipart file upload/download with SHA-256 checksums, live Contact directory & presence + incoming call alerts, consent-gated WebM recording upload & streaming playback.

### 3. DUET UI/UX & Android Application (`web/`, `android/`)
- **Full 7-Section Navigation**: Home, Meetings, Calendar, Team Chat, Contacts, Recordings, Settings — responsive across desktop, tablet, and mobile.
- **Dual Dark & Light Themes**: Preserved DUET mint (`#81efcc`) & periwinkle (`#afadff`) identity.
- **Meeting Stage**: Gallery View, Speaker View, Fullscreen mode, active-speaker detection (`AnalyserNode`), floating emoji reactions, Raise Hand, live RTT stats.
- **Preserved Legacy Functionality**: Original Direct 1:1 offline `duet1.` WebRTC pairing, Zoom Web App & ID/link launcher (`app.zoom.us/wc`), and Jitsi Meet room generator + Android Calendar invite.
- **Android Native Enhancements (`app.duet.calls` v2.0)**: `CallForegroundService` (`camera|microphone|mediaProjection` + `PARTIAL_WAKE_LOCK`), real `MediaProjection` screen capture bridge, `AudioRouteManager` (Speaker / Earpiece / Bluetooth), file chooser & DownloadManager support, `OnBackInvokedCallback`, and signed Debug + Release APKs.

---

## Pending / Future Production Roadmap Items
1. **External Coturn Deployment & TLS Reverse Proxy**: Deploying `duet-server` behind Caddy/Nginx with HTTPS/WSS + an external `coturn` relay for production internet traversal across symmetric NATs.
2. **Simulcast / SVC Bandwidth Adaptation**: Extending `duet-server` SFU `TrackLocalStaticRTP` forwarding to select high/mid/low simulcast layers per subscriber viewport size for 25+ participant rooms.
3. **End-to-End Media Encryption (Insertable Streams / SFrame)**: Adding client-side frame encryption on top of DTLS-SRTP for zero-knowledge SFU forwarding.
4. **Push Notifications (FCM / UnifiedPush)**: Waking backgrounded Android devices for incoming calls when the app process is terminated.
5. **On-Device Android Instrumentation Tests**: Executing Espresso/UIAutomator tests on a physical Android device or KVM-accelerated Android emulator (not present in this headless Linux VM).
