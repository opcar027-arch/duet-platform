# DUET Platform — Build & Run Instructions

## Prerequisites
- **Rust & Cargo**: `1.97+` (verified on `1.100.0`) with targets `aarch64-linux-android` and `x86_64-linux-android`
- **Blood Compiler**: `0.0.28` (`~/.blood/bin/blood`) + Clang 16+
- **Android SDK & NDK**: API 35 (`platforms;android-35`), `build-tools;35.0.0`, `ndk;29.0.14206865`, Gradle 8.8+, JDK 21 (or 17)
- **Node.js & npm**: Node `24.14+` (for Fast Anything profiling & Playwright E2E tests)

---

## 1. Build Blood Core Module (`blood-core`)
```bash
export PATH="$HOME/.blood/bin:$PATH"
cd duet-platform/blood-core
blood check
blood lint
blood test
mkdir -p dist
blood build --release --emit staticlib --emit-header dist/duet_blood.h -o dist/libduet_blood.a
```

*(Optional Android ARM64 `cdylib` cross-build verification)*:
```bash
export ANDROID_NDK_HOME=/opt/android-sdk/ndk/29.0.14206865
blood build --release --target android-arm64 --emit cdylib -o dist/libduet_blood_arm64.so
```

---

## 2. Build & Test Rust Backend (`backend`)
```bash
cd duet-platform/backend
cargo test --workspace
cargo build --release --workspace
```

### Run the Backend Server
```bash
export DUET_BIND="0.0.0.0:8443"
export DUET_DATA_DIR="./duet-data"
export DUET_WEB_DIR="../web"
export DUET_PUBLIC_URL="http://127.0.0.1:8443"
# Optional TURN server configuration (secrets stay on server only):
# export DUET_TURN_URLS="turn:turn.example.com:3478?transport=udp,turn:turn.example.com:3478?transport=tcp"
# export DUET_TURN_SECRET="your-coturn-static-auth-secret"
./target/release/duet-server
```

---

## 3. Build Android Native JNI (`native-android`) & Android APK (`android`)
```bash
cd duet-platform/native-android
cargo build --release --target aarch64-linux-android
cargo build --release --target x86_64-linux-android

mkdir -p ../android/app/src/main/jniLibs/arm64-v8a ../android/app/src/main/jniLibs/x86_64
cp target/aarch64-linux-android/release/libduet_native.so ../android/app/src/main/jniLibs/arm64-v8a/
cp target/x86_64-linux-android/release/libduet_native.so ../android/app/src/main/jniLibs/x86_64/

# Sync web assets into Android APK
cp ../web/index.html ../web/styles.css ../web/app.js ../android/app/src/main/assets/

cd ../android
gradle testDebugUnitTest assembleDebug assembleRelease
```
Built APKs:
- `android/app/build/outputs/apk/debug/app-debug.apk`
- `android/app/build/outputs/apk/release/app-release.apk`

---

## 4. Run Automated Multi-Client E2E Tests & Fast Anything Profiling
```bash
cd duet-platform/tests
npm install
node e2e_test.mjs

# Fast Anything resource & latency profiling
fast-anything resources -- node bench.mjs
```
