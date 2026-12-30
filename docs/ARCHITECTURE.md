# DUET v2.0 — Platform Architecture Documentation

## 1. High-Level System Topology

```
+-------------------------------------------------------------------+
|                     DUET Clients (Web & Android)                   |
|                                                                   |
|  +---------------------------+    +----------------------------+  |
|  |  Android APK (app.duet)   |    |  Desktop / Mobile Browser  |  |
|  |  - MainActivity + WebView |    |  - Same responsive web UI  |  |
|  |  - CallForegroundService  |    |  - getDisplayMedia()       |  |
|  |  - MediaProjection Screen |    |  - setSinkId() routing     |  |
|  |  - AudioRouteManager      |    |                            |  |
|  |  - libduet_native.so (JNI)|    |                            |  |
|  +-------------+-------------+    +-------------+--------------+  |
|                |  HTTPS/REST + WSS + WebRTC     |                 |
+----------------+--------------------------------+-----------------+
                 v                                v
+-------------------------------------------------------------------+
|                DUET Backend (Rust: duet-server)                   |
|                                                                   |
|  +------------------+  +------------------+  +-----------------+  |
|  | Axum HTTP / WS   |  |  WebRTC SFU      |  | Blood Core FFI  |  |
|  | - Auth (Argon2   |  |  (webrtc-rs)     |  | (libduet_blood) |  |
|  |   + HS256 JWT)   |  |  - RTP Forward   |  | - Sharded GCRA  |  |
|  | - Meetings/ICS   |  |  - PLI Keyframes |  |   Rate Limiter  |  |
|  | - Team Chat      |  |  - Trickle ICE   |  | - PCM16 VAD/RMS |  |
|  | - Waiting Room   |  |  - Glare-free    |  | - ID Normalizer |  |
|  | - Host Controls  |  |    Pre-allocated |  +-----------------+  |
|  | - Files & Recs   |  |    Transceivers  |                       |
|  +--------+---------+  +------------------+                       |
|           v                                                       |
|  +-------------------------------------------------------------+  |
|  | SQLite (WAL mode) + Disk Blob Store (files/, recordings/)   |  |
|  +-------------------------------------------------------------+  |
+-------------------------------------------------------------------+
```

---

## 2. WebRTC SFU & Signaling Architecture (`duet-server/src/sfu.rs`, `ws.rs`)

### Glare-Free Pre-Allocated Transceiver Protocol
- Every participant opens an `RTCPeerConnection` with **1 audio transceiver (`sendrecv`)** and **2 video transceivers (`sendrecv`)** upfront (`camera` slot 0, `screen` slot 1), sending `video_mids` in its initial `rtc_offer`.
- Toggling microphone, toggling camera, switching front/rear camera, or starting/stopping screen share calls `RTCRtpSender.replaceTrack(...)` locally — eliminating upstream SDP renegotiation and offer/answer race conditions.
- Downstream media from other participants is dynamically attached to `TrackLocalStaticRTP` senders by the Rust SFU (`trigger_peer_sync` with `Dirty` + `Notify` batching and `Sendonly` `add_transceiver_from_track` fallback on reconnect), serialized per peer with `negotiate_lock` and client-side `sigQueue` + Perfect Negotiation rollback support.
- Each remote stream uses deterministic `stream_id` naming (`duet-{peer_id}` for camera+mic, `duet-screen-{peer_id}` for screen share) paired with explicit `track_map` signaling events.
- Periodic RTCP `PictureLossIndication` (PLI) packets ensure newly joined subscribers receive video keyframes within milliseconds.

### Security, ICE/STUN/TURN & Privacy
- Passwords and meeting passcodes are hashed with **Argon2id** (`argon2 0.5`).
- Session tokens are signed with **HMAC-SHA256** (`DUET_JWT_SECRET` generated on first start or injected via env).
- Ephemeral **TURN REST credentials** (RFC 5766 `HMAC-SHA1`) are minted server-side per authenticated user via `/api/rtc/ice-config`; `DUET_TURN_SECRET` is never exposed to frontend assets.
- All file uploads are stored by UUID filename with SHA-256 checksums, 25 MB limit, and `Content-Disposition: attachment` headers.

---

## 3. Native Modules (Rust & Blood)

| Module | Language | Target | Purpose |
|---|---|---|---|
| `blood-core` (`libduet_blood.a`) | Blood 0.0.28 | `linux-x64` (`staticlib`) | Sharded 128-bit GCRA rate limiter (`ratelimit.ShardedKeyedLimiter`), zero-alloc PCM16 audio RMS/peak/VAD scoring, Meeting ID normalization. |
| `crates/duet-blood-ffi` | Rust | `linux-x64` | Safe FFI wrapper linking `libduet_blood.a` into `duet-server` via `build.rs`. |
| `native-android` (`libduet_native.so`) | Rust | `arm64-v8a`, `x86_64` | Android JNI module providing bounded raw-Deflate/Base64 `duet1.` invite pack/open and canonical Meeting ID formatting. |

---

## 4. Android Application Architecture (`android/`, `app.duet.calls` v2.0)

- **`MainActivity.java`**: Hosts the primary DUET WebView (`https://appassets.androidplatform.net/index.html`) with strict path-traversal-safe asset serving, file chooser (`onShowFileChooser`), download manager integration, `OnBackInvokedCallback` (API 33+), Zoom WebView overlay (`‹ Duet` / `Open externally`), and Jitsi external launcher.
- **`CallForegroundService.java`**: Declares `camera|microphone|mediaProjection` foreground service types, holds a `PARTIAL_WAKE_LOCK` during active calls, and executes real `MediaProjection` + `VirtualDisplay` + `ImageReader` screen capture streaming JPEG frames into `window.__duetOnNativeScreenFrame`.
- **`AudioRouteManager.java`**: Switches hardware audio routing (`speaker`, `earpiece`, `bluetooth`) via `AudioManager.setCommunicationDevice` (API 31+) or legacy SCO/speakerphone APIs (API 26–30).
- **`NativeBridge.java`**: Loads `libduet_native.so` with pure-Java fallback.

---

## 5. Production Deployment & Infrastructure Cost Considerations

Before deploying externally, note the following infrastructure requirements:
1. **TLS Termination (Required for Android/Browser WebRTC over non-localhost)**: Reverse proxy (Caddy/Nginx/Cloudflare) terminating HTTPS/WSS in front of `duet-server` (WebRTC `getUserMedia` requires a secure context on non-localhost origins).
2. **TURN Relay (`coturn`)**: Needed for clients behind symmetric NATs or strict cellular firewalls. Configure `DUET_TURN_URLS` and `DUET_TURN_SECRET`. Typical relay bandwidth cost: ~1.5–2.5 Mbps per relayed video stream; a small VPS ($6–$24/mo) handles ~50–150 concurrent relayed streams, while SFU CPU scales linearly with room fan-out (~1 vCPU per 50–100 HD forwarded streams).
3. **Storage**: Local disk or object storage for `files/` and `recordings/` WebM blobs (~15–40 MB/hour per recorded meeting).
