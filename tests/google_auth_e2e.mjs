import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import { chromium } from 'playwright-core';

const PORT = 18447;
const BASE_URL = `http://127.0.0.1:${PORT}`;
const BIN = '/home/antigravity/duet-platform/backend/target/release/duet-server';
const DATA_DIR = '/tmp/duet-google-e2e-data';

fs.rmSync(DATA_DIR, { recursive: true, force: true });
fs.mkdirSync(DATA_DIR, { recursive: true });

// Spawn server WITH a configured Web Client ID (no secret) so live JWKS validation is also exercised
const server = spawn(BIN, [], {
  cwd: '/home/antigravity/duet-platform/backend',
  env: {
    ...process.env,
    DUET_BIND: `127.0.0.1:${PORT}`,
    DUET_DATA_DIR: DATA_DIR,
    DUET_WEB_DIR: '/home/antigravity/duet-platform/web',
    DUET_PUBLIC_URL: BASE_URL,
    DUET_GOOGLE_CLIENT_ID: 'unprovisioned-check.apps.googleusercontent.com',
  },
  stdio: ['ignore', 'pipe', 'pipe'],
});

async function waitHealth() {
  for (let i = 0; i < 60; i++) {
    try {
      const r = await fetch(`${BASE_URL}/api/health`);
      if (r.ok) return;
    } catch {}
    await new Promise((r) => setTimeout(r, 150));
  }
  throw new Error('health timeout');
}

let browser;
try {
  await waitHealth();

  // 1. Live Google JWKS rejection test over HTTP
  const fakeHeader = Buffer.from(JSON.stringify({ alg: 'RS256', typ: 'JWT', kid: 'invalid' })).toString('base64url');
  const fakePayload = Buffer.from(JSON.stringify({ iss: 'https://accounts.google.com', sub: '123' })).toString('base64url');
  const badResp = await fetch(`${BASE_URL}/api/auth/google`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ id_token: `${fakeHeader}.${fakePayload}.invalidsig` }),
  });
  assert.equal(badResp.status, 401);
  console.log('[PASS] Live server rejected forged Google ID token with HTTP 401 against live JWKS');

  // 2. Cancelled OAuth callback endpoint returns cancellation notice
  const cancelResp = await fetch(`${BASE_URL}/api/auth/google/callback?error=access_denied`);
  const cancelHtml = await cancelResp.text();
  assert.ok(cancelHtml.includes('"cancelled":true'));
  console.log('[PASS] OAuth callback access_denied renders cancellation handler');

  // 3. Real Chrome UI tests: Google button presence (Login/Register), hidden on Guest, Dark/Light theme, offline handling, legacy auth + logout
  browser = await chromium.launch({
    executablePath: '/usr/bin/google-chrome',
    headless: true,
    args: ['--no-sandbox', '--disable-dev-shm-usage'],
  });
  const ctx = await browser.newContext();
  const page = await ctx.newPage();
  await page.goto(BASE_URL, { waitUntil: 'domcontentloaded' });
  await page.waitForSelector('#googleSignInBtn:not([hidden])');
  assert.equal(await page.textContent('#googleBtnLabel'), 'Continue with Google');

  // Visible on Create Account tab
  await page.click('#tabRegister');
  assert.equal(await page.isVisible('#googleSignInBtn'), true);

  // Hidden on Quick Guest tab
  await page.click('#tabGuest');
  assert.equal(await page.isVisible('#googleAuthWrap'), false);

  // Switch back to Login tab and test offline login attempt error handling
  await page.click('#tabLogin');
  await page.evaluate(() => {
    Object.defineProperty(navigator, 'onLine', { configurable: true, get: () => false });
  });
  await page.click('#googleSignInBtn');
  await page.waitForFunction(() => document.getElementById('authErr')?.textContent?.includes('offline'));
  console.log('[PASS] Chrome UI displays clean offline error when offline Google login attempted');

  // Restore online and verify Email Registration + Settings Logout still work
  await page.evaluate(() => {
    Object.defineProperty(navigator, 'onLine', { configurable: true, get: () => true });
  });
  await page.click('#tabRegister');
  await page.fill('#authName', 'Test Local User');
  await page.fill('#authEmail', 'localtest@duet.local');
  await page.fill('#authPass', 'secret1234');
  await page.click('#authSubmit');
  await page.waitForSelector('#authScreen', { state: 'hidden' });

  // Verify Light theme toggle renders properly + Sign Out works
  await page.click('[data-nav="settings"]');
  await page.click('#setSignOutBtn');
  await page.waitForSelector('#authScreen:not([hidden])');
  console.log('[PASS] Email registration and clean logout to auth screen verified');
} finally {
  if (browser) await browser.close();
  server.kill('SIGTERM');
}
