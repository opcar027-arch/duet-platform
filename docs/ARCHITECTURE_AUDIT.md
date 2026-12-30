# DUET — Original APK Architecture Audit (v1.1)

## 1. Executive Summary
The original `Duet-ls9wdr.apk` (`app.duet.calls`, `versionCode=11`, `versionName="1.1"`) is a lightweight **25 KB** Android application built directly on `android.app.Activity` + `android.webkit.WebView` with two bundled web assets (`index.html`, `app.js`) and zero third-party Android/Kotlin dependencies.

While its existing flows (Zoom Web App launcher, Jitsi Meet room generator + Android Calendar invite intent, and manual copy-paste 1-to-1 WebRTC pairing) are clean and security-conscious, it lacks a real-time backend, multi-participant native conferencing, TURN relays, background call services, audio routing, working screen sharing, scheduling persistence, team chat, contacts, and recordings.

---

## 2. APK Inventory & Manifest Audit

| Property | Value |
|---|---|
| Package | `app.duet.calls` |
| Version | `1.1` (`versionCode: 11`) |
| SDK Levels | `minSdkVersion=26`, `targetSdkVersion=35`, `compileSdkVersion=35` |
| APK Contents | `AndroidManifest.xml`, `classes.dex` (13.8 KB), `resources.arsc` (572 B), `res/drawable/icon.xml` (1.05 KB), `assets/index.html` (9.5 KB), `assets/app.js` (11.1 KB) |
| Declared Permissions | `INTERNET`, `CAMERA`, `RECORD_AUDIO`, `MODIFY_AUDIO_SETTINGS` |
| Hardware Features (`required=false`) | `camera`, `camera.autofocus`, `microphone` |
| Security Flags | `allowBackup="false"`, `usesCleartextTraffic="false"` |
| Activities | `.MainActivity` (`exported=true`, `configChanges=0x4a0`, `windowSoftInputMode=adjustResize`) |

### Manifest Gaps for a Production Conferencing App
- Missing `ACCESS_NETWORK_STATE` (cannot observe network transitions / Wi-Fi ↔ cellular handoff cleanly).
- Missing `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_MICROPHONE`, `FOREGROUND_SERVICE_CAMERA`, `FOREGROUND_SERVICE_MEDIA_PROJECTION` (Android 14+ requires these for active calls in background and screen sharing).
- Missing `POST_NOTIFICATIONS` (API 33+ call controls & incoming call/meeting alerts).
- Missing `BLUETOOTH_CONNECT` (API 31+ Bluetooth headset audio routing).
- Missing `WAKE_LOCK` (prevent CPU sleep during audio-only or backgrounded calls).

---

## 3. Android Native Layer (`MainActivity.java` via `classes.dex`)

`MainActivity` manages two `WebView` instances inside a vertical `LinearLayout` (`#FF101519`):
1. **`home` (`local = true`)**:
   - Loads `https://appassets.androidplatform.net/index.html`.
   - `shouldInterceptRequest` strictly serves **only** `/index.html` (`text/html`) and `/app.js` (`text/javascript`) from `AssetManager`, returning `403 Forbidden` for every other URL.
   - Attaches `@JavascriptInterface` object `Mobile` (`MainActivity$Local`) with two methods:
     - `code(op, body)`: Compresses (`Deflater(6, nowrap=true)`) and Base64 URL-safe encodes (`flags=11`) strings up to `98,304` bytes with `"duet1."` prefix (`op == "pack"`), or decodes/inflates `"duet1.*"` payloads (`<= 98,304` bytes).
     - `calendar(url, startMs, endMs)`: Strictly validates `url` against `https://meet[.]jit[.]si/Duet[a-f0-9]{32}` and duration `0 < endMs - startMs <= 86,400,000` (24h), then opens `Intent.ACTION_INSERT` on `CalendarContract.Events.CONTENT_URI`.
2. **`zoom` (`local = false`, created on demand)**:
   - Triggered by `shouldOverrideUrlLoading` when `home` navigates to `https://*.zoom.us` or `https://*.zoom.com` (no userinfo, default port).
   - Shows a native top bar (`bar`) with `‹ Duet` (`closeZoom()`) and `Open externally` (`ACTION_VIEW` + `CATEGORY_BROWSABLE`).
   - `meet.jit.si` links open externally in the system browser/Jitsi app (`openExternal()`).
3. **WebView Settings & Permissions**:
   - `setJavaScriptEnabled(true)`, `setDomStorageEnabled(true)`, `setAllowContentAccess(false)`, `setAllowFileAccess(false)`, `setMediaPlaybackRequiresUserGesture(false)`, `setMixedContentMode(1)` (`MIXED_CONTENT_NEVER_ALLOW`).
   - `WebChromeClient.onPermissionRequest` maps only `AUDIO_CAPTURE` -> `RECORD_AUDIO` and `VIDEO_CAPTURE` -> `CAMERA` for `https://appassets.androidplatform.net` (local) or `isZoom(origin)` (Zoom WebView), denying all other resources.

---

## 4. Web Assets & Existing Feature Audit (`assets/index.html`, `assets/app.js`)

### Preserved Working Functionality
1. **Zoom Web App & Join by ID/Link**:
   - `joinTarget(raw)` parses 9–11 digit meeting IDs or `https://*.zoom.{us,com}/{j,wc/join,wc,w}/<id>` (preserving `?pwd=`) into `https://app.zoom.us/wc/<id>/join`.
   - Quick-launch button for `https://app.zoom.us/wc`.
2. **Jitsi Group Room & Calendar Invite**:
   - Generates cryptographically random 128-bit hex room ID (`https://meet.jit.si/Duet<32hex>`).
   - Clipboard copy + `Mobile.calendar()` native calendar event creation.
3. **Direct 1-to-1 WebRTC (`duet1.` Manual Signaling)**:
   - Host creates `RTCPeerConnection` + `'duet'` `RTCDataChannel`, attaches `audio` & `video` `sendrecv` transceivers, gathers ICE up to 10s (`stun:stun.l.google.com:19302` if "Internet mode" enabled), packs SDP via `Mobile.code('pack', ...)`.
   - Guest unpacks offer via `Mobile.code('open', ...)`, generates answer, packs reply; host applies reply to connect.
   - In-call controls: Mic toggle, Camera toggle (`replaceTrack`), Raise hand, Clap reaction, ephemeral in-call chat (`<= 150` messages), `Play call audio` autoplay fallback.

---

## 5. Bugs, Security Notes & Architectural Limitations

1. **No Real-Time Signaling Server**: 1-to-1 calls require manual out-of-band copy-paste of multi-kilobyte `duet1.` SDP tokens.
2. **No Multi-Participant Native Rooms**: Group meetings delegate entirely to external Jitsi (`meet.jit.si`, which now blocks unauthenticated room creation) or Zoom WebView.
3. **No TURN Relay / NAT Traversal**: Only Google STUN (`stun.l.google.com:19302`) is configured; symmetric NATs and restrictive mobile carrier networks fail.
4. **Dead Screen Share Control**: `#share` in `index.html` has `hidden` and is never unhiding in `app.js`. Even if visible, Android WebView does not grant `getDisplayMedia()` without a native `MediaProjection` + `ForegroundService` pipeline.
5. **Hardcoded Asset Allowlist**: `shouldInterceptRequest` rejects anything other than `/index.html` and `/app.js` with HTTP 403, blocking modular CSS, icons, JS modules, or WASM.
6. **Hardcoded Calendar Regex**: `MainActivity$Local.calendar` rejects native DUET room links and Zoom links because it only accepts `meet.jit.si/Duet[a-f0-9]{32}`.
7. **Runtime UI Text Conflict**: `app.js` lines 48–51 mutate `#joinGroup` and `#joinBox` after `DOMContentLoaded` to say "Join Zoom" only, contradicting the HTML copy that mentions Jitsi links too (even though `joinTarget()` still parses Jitsi URLs).
8. **Missing Device/Media Controls**: No camera front/back switch, no speakerphone/earpiece/Bluetooth audio selector, no gallery/speaker view, no fullscreen mode, no waiting room, no host controls, no participant management, no file sharing, no recordings, no persistence/auth, and no light/dark theme toggle.
9. **Deprecated Android APIs**: Uses `onBackPressed()` (deprecated API 33+), `getSystemWindowInset*()` (deprecated API 30+), and lacks `ForegroundService` for active calls.
