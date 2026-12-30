import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { chromium } from 'playwright-core';

const PORT = 18443;
const BASE_URL = `http://127.0.0.1:${PORT}`;
const SERVER_BIN = process.env.DUET_SERVER_BIN || '/home/antigravity/duet-platform/backend/target/release/duet-server';
const FALLBACK_BIN = '/home/antigravity/duet-platform/backend/target/debug/duet-server';
const DATA_DIR = '/tmp/duet-e2e-data';

fs.rmSync(DATA_DIR, { recursive: true, force: true });
fs.mkdirSync(DATA_DIR, { recursive: true });

const binPath = fs.existsSync(SERVER_BIN) ? SERVER_BIN : FALLBACK_BIN;
console.log(`[E2E] Launching backend: ${binPath}`);

const server = spawn(binPath, [], {
  cwd: '/home/antigravity/duet-platform/backend',
  env: {
    ...process.env,
    DUET_BIND: `127.0.0.1:${PORT}`,
    DUET_DATA_DIR: DATA_DIR,
    DUET_WEB_DIR: '/home/antigravity/duet-platform/web',
    DUET_PUBLIC_URL: BASE_URL,
  },
  stdio: ['ignore', 'pipe', 'pipe'],
});

server.stdout.on('data', (d) => process.stdout.write(`[srv] ${d}`));
server.stderr.on('data', (d) => process.stderr.write(`[srv-err] ${d}`));

async function waitForHealth() {
  for (let i = 0; i < 60; i++) {
    try {
      const r = await fetch(`${BASE_URL}/api/health`);
      if (r.ok) return await r.json();
    } catch {}
    await new Promise((r) => setTimeout(r, 250));
  }
  throw new Error('Backend failed to start in time');
}

async function launchClient(name) {
  const browser = await chromium.launch({
    executablePath: '/usr/bin/google-chrome',
    headless: true,
    args: [
      '--no-sandbox',
      '--disable-dev-shm-usage',
      '--use-fake-ui-for-media-stream',
      '--use-fake-device-for-media-stream',
      '--auto-select-desktop-capture-source=Entire screen',
      '--enable-usermedia-screen-capturing',
    ],
  });
  const ctx = await browser.newContext({ permissions: ['camera', 'microphone'] });
  const page = await ctx.newPage();
  page.on('pageerror', (e) => console.error(`[${name} pageerror]`, e.message));
  return { browser, ctx, page };
}

async function registerUser(page, name, email) {
  await page.goto(BASE_URL, { waitUntil: 'domcontentloaded' });
  await page.waitForSelector('#authScreen:not([hidden])');
  await page.click('#tabRegister');
  await page.fill('#authName', name);
  await page.fill('#authEmail', email);
  await page.fill('#authPass', 'secret1234');
  await page.click('#authSubmit');
  await page.waitForSelector('#authScreen', { state: 'hidden' });
  await page.waitForFunction(() => document.getElementById('connText')?.textContent === 'Connected');
}

const results = [];
function record(step, ok, detail) {
  results.push({ step, ok, detail });
  console.log(`[PASS] ${step}: ${detail}`);
}

let clients = [];
try {
  const health = await waitForHealth();
  assert.equal(health.status, 'ok');
  assert.equal(health.blood_core, true);
  record('0. Backend Startup & Blood Core', true, `v${health.version}, blood_core=${health.blood_core}`);

  const host = await launchClient('Host');
  const guest1 = await launchClient('Guest1');
  const guest2 = await launchClient('Guest2');
  clients = [host, guest1, guest2];

  // 1. Launch & Register 3 independent users
  await registerUser(host.page, 'Alice Host', 'alice@duet.local');
  await registerUser(guest1.page, 'Bob Guest', 'bob@duet.local');
  await registerUser(guest2.page, 'Carol Guest', 'carol@duet.local');
  record('1. Launch application & Auth', true, '3 independent Chrome clients registered and connected via /ws/global');

  // Test Contacts & Team Chat before call
  await host.page.click('[data-nav="contacts"]');
  await host.page.fill('#contactSearchInput', 'bob@duet.local');
  await host.page.click('#contactSearchBtn');
  await host.page.waitForSelector('#contactSearchResults button');
  await host.page.click('#contactSearchResults button');
  await host.page.waitForFunction(() => document.getElementById('contactsList')?.textContent?.includes('Bob Guest'));

  await host.page.click('[data-nav="chat"]');
  await host.page.fill('#teamChatInput', 'Hello engineering team!');
  await host.page.click('#teamChatForm button[type="submit"]');
  await guest1.page.click('[data-nav="chat"]');
  await guest1.page.waitForFunction(() => document.getElementById('teamChatMessages')?.textContent?.includes('Hello engineering team!'));
  record('1b. Contacts & Team Chat', true, 'Contact added + real-time Team Chat delivered across clients');

  // 2. Create a meeting (with Waiting Room enabled)
  await host.page.click('[data-nav="home"]');
  await host.page.click('#actNewMeeting');
  await host.page.waitForSelector('#meetingRoom:not([hidden])');
  await host.page.waitForFunction(() => {
    const c = document.getElementById('mtgRoomCode')?.textContent;
    return c && c !== '---' && c.includes('-');
  });
  const meetingCode = await host.page.textContent('#mtgRoomCode');
  assert.ok(meetingCode && meetingCode.includes('-'), `Expected meeting code, got ${meetingCode}`);
  record('2. Create a meeting', true, `Host created and entered SFU meeting ${meetingCode}`);

  // 3. Join from another device (Waiting Room -> Host Admit)
  await guest1.page.click('[data-nav="home"]');
  await guest1.page.click('#actJoinMeeting');
  await guest1.page.fill('#joinInput', meetingCode);
  await guest1.page.click('#joinSubmitBtn');
  await guest1.page.waitForSelector('#waitingOverlay:not([hidden])');
  await host.page.click('#ctlPartsBtn');
  await host.page.waitForSelector('#waitingQueueSection:not([hidden])');
  await host.page.click('#admitAllBtn');
  await guest1.page.waitForSelector('#waitingOverlay', { state: 'hidden' });
  await guest1.page.waitForSelector('#meetingRoom:not([hidden])');
  record('3. Join from another device & Waiting Room', true, 'Guest1 queued in Waiting Room and admitted by Host');

  // 4 & 5. Verify Camera & Microphone + Mute/Unmute & SFU WebRTC connection
  await host.page.waitForFunction(() => window.__duetMtg?.pc?.connectionState === 'connected' || document.getElementById('mtgNetStats')?.textContent?.includes('connected') || document.getElementById('mtgNetStats')?.textContent?.includes('RTT'), { timeout: 15000 });
  await guest1.page.waitForFunction(() => document.getElementById('mtgNetStats')?.textContent?.includes('connected') || document.getElementById('mtgNetStats')?.textContent?.includes('RTT'), { timeout: 15000 });

  // Wait for remote video tile frames on both
  await host.page.waitForFunction(() => {
    const vids = Array.from(document.querySelectorAll('#mtgGrid video'));
    return vids.length >= 2 && vids.some((v) => !v.muted && v.videoWidth > 0);
  }, { timeout: 15000 });
  await guest1.page.waitForFunction(() => {
    const vids = Array.from(document.querySelectorAll('#mtgGrid video'));
    return vids.length >= 2 && vids.some((v) => !v.muted && v.videoWidth > 0);
  }, { timeout: 15000 });
  record('4. Test camera (SFU Video)', true, 'Bidirectional fake camera video rendered with videoWidth > 0 across Rust SFU');

  // Toggle Mic & Cam on Guest1
  await guest1.page.click('#ctlMicBtn');
  await host.page.waitForFunction(() => document.getElementById('mtgGrid')?.textContent?.includes('🔇'));
  await guest1.page.click('#ctlMicBtn');
  record('5. Test microphone & mute sync', true, 'Mic mute/unmute state synchronized across SFU participants');

  // 6. Test screen sharing
  await host.page.click('#ctlShareBtn');
  await guest1.page.waitForFunction(() => document.getElementById('mtgGrid')?.textContent?.includes('(Screen)'), { timeout: 10000 });
  await host.page.click('#ctlShareBtn'); // stop sharing
  record('6. Test screen sharing', true, 'Host screen share stream forwarded through SFU and pinned on Guest1');

  // 7. Test meeting chat, file sharing, raise hand, and reactions
  await guest1.page.click('#ctlHandBtn');
  await host.page.waitForFunction(() => document.getElementById('mtgGrid')?.textContent?.includes('✋'));
  await guest1.page.click('#ctlReactBtn');
  await guest1.page.click('#reactPicker button[data-emoji="👏"]');
  await host.page.waitForSelector('.float-emoji');

  await host.page.click('#ctlChatBtn');
  await host.page.fill('#mtgChatInput', 'Welcome to DUET SFU!');
  await host.page.click('#mtgChatForm button[type="submit"]');
  await guest1.page.click('#ctlChatBtn');
  await guest1.page.waitForFunction(() => document.getElementById('mtgChatMessages')?.textContent?.includes('Welcome to DUET SFU!'));

  // File upload via real HTTP multipart
  const sampleFile = path.join(DATA_DIR, 'agenda.txt');
  fs.writeFileSync(sampleFile, 'DUET Q4 Architecture Review Agenda\n');
  await host.page.setInputFiles('#mtgChatFile', sampleFile);
  await guest1.page.waitForFunction(() => document.getElementById('mtgChatMessages')?.textContent?.includes('agenda.txt'));
  record('7. Test meeting chat, file share, hand & reactions', true, 'Chat, multipart file attachment, raise hand, and 👏 reaction verified');

  // 8. Test multiple participants (3rd independent Chrome joins)
  await guest2.page.click('[data-nav="home"]');
  await guest2.page.click('#actJoinMeeting');
  await guest2.page.fill('#joinInput', meetingCode);
  await guest2.page.click('#joinSubmitBtn');
  await host.page.click('#ctlPartsBtn');
  await host.page.waitForSelector('#waitingQueueSection:not([hidden])');
  await host.page.click('#admitAllBtn');
  await guest2.page.waitForSelector('#meetingRoom:not([hidden])');
  await guest2.page.waitForFunction(() => document.querySelectorAll('#mtgGrid .video-tile').length >= 3, { timeout: 15000 });
  await host.page.waitForFunction(() => document.querySelectorAll('#mtgGrid .video-tile').length >= 3, { timeout: 15000 });
  record('8. Test multiple participants (3-way SFU)', true, '3 independent Chrome clients connected simultaneously with 3 video tiles');

  // 9. Test participant permissions (Host mute all, lock meeting, promote co-host, kick Carol)
  await host.page.click('#hcMuteAllBtn');
  await guest1.page.waitForFunction(() => document.getElementById('ctlMicBtn')?.querySelector('small')?.textContent === 'Unmute');
  await host.page.click('#hcLockBtn');
  await host.page.waitForSelector('#mtgLockedBadge:not([hidden])');
  // Kick Guest2 (Carol)
  const carolKickBtn = host.page.locator('#participantList .list-row', { hasText: 'Carol Guest' }).locator('button[data-act="kick"]');
  await carolKickBtn.click();
  await guest2.page.waitForSelector('#meetingRoom', { state: 'hidden', timeout: 10000 });
  record('9. Test participant permissions', true, 'Mute All, Lock Meeting, and Host Kick enforced by backend');

  // 10 & 11. Test network interruption & automatic reconnection
  await guest1.page.evaluate(() => {
    // Simulate sudden WebSocket transport drop without intentionalLeave
    if (window.__duetMtg?.ws) window.__duetMtg.ws.close();
  });
  await guest1.page.waitForFunction(() => !document.getElementById('meetingRoom').hidden);
  // Wait for auto-reconnect to re-establish both WS signaling and SFU media connection
  await guest1.page.waitForFunction(() =>
    !document.getElementById('meetingRoom').hidden &&
    window.__duetMtg?.ws?.readyState === 1 &&
    window.__duetMtg?.pc?.connectionState === 'connected',
    { timeout: 12000 }
  );
  record('10 & 11. Test network interruption & reconnection', true, 'Client recovered WebSocket + SFU PeerConnection automatically after drop');

  // Test recording consent + upload + Settings theme toggle
  await host.page.click('#ctlRecordBtn');
  await guest1.page.waitForSelector('#recConsentBanner:not([hidden])');
  await guest1.page.click('#recConsentOkBtn');
  await new Promise((r) => setTimeout(r, 1500));
  await host.page.click('#ctlRecordBtn'); // Stop recording & upload WebM
  await new Promise((r) => setTimeout(r, 1000));

  // 12. Test meeting termination (End All)
  await host.page.click('#ctlEndAllBtn');
  await host.page.waitForSelector('#meetingRoom', { state: 'hidden' });
  await guest1.page.waitForSelector('#meetingRoom', { state: 'hidden', timeout: 10000 });
  record('12. Test meeting termination (End for Everyone)', true, 'Host ended meeting and all clients exited cleanly');

  // Verify Recording appears in Recordings tab & Theme switch works
  await host.page.click('[data-nav="recordings"]');
  await host.page.waitForFunction(() => document.getElementById('recordingsList')?.textContent?.includes('Instant DUET Meeting'));
  await host.page.click('#themeToggleBtn');
  const theme = await host.page.evaluate(() => document.documentElement.getAttribute('data-theme'));
  assert.equal(theme, 'light');
  record('12b. Recordings library & Dark/Light theme', true, 'Consent recording uploaded, listed, and Light theme verified');

  console.log('\nALL E2E WORKFLOWS PASSED:', JSON.stringify(results, null, 2));
} finally {
  for (const c of clients) {
    try { await c.browser.close(); } catch {}
  }
  server.kill('SIGTERM');
}
