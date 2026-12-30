import { spawn } from 'node:child_process';
import fs from 'node:fs';
import WebSocket from 'ws';

const PORT = 18444;
const BASE_URL = `http://127.0.0.1:${PORT}`;
const BIN = process.env.DUET_SERVER_BIN || '/home/antigravity/duet-platform/backend/target/debug/duet-server';
const DATA_DIR = '/tmp/duet-bench-data';

fs.rmSync(DATA_DIR, { recursive: true, force: true });
fs.mkdirSync(DATA_DIR, { recursive: true });

const t0 = performance.now();
const server = spawn(BIN, [], {
  cwd: '/home/antigravity/duet-platform/backend',
  env: {
    ...process.env,
    DUET_BIND: `127.0.0.1:${PORT}`,
    DUET_DATA_DIR: DATA_DIR,
    DUET_WEB_DIR: '/home/antigravity/duet-platform/web',
    DUET_PUBLIC_URL: BASE_URL,
  },
  stdio: ['ignore', 'ignore', 'ignore'],
});

async function waitHealth() {
  for (let i = 0; i < 100; i++) {
    try {
      const r = await fetch(`${BASE_URL}/api/health`);
      if (r.ok) return performance.now() - t0;
    } catch {}
    await new Promise((r) => setTimeout(r, 20));
  }
  throw new Error('health timeout');
}

try {
  const startupMs = await waitHealth();

  // Guest token
  const authRes = await fetch(`${BASE_URL}/api/auth/guest`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ display_name: 'BenchUser' }),
  });
  const { token } = await authRes.json();

  // Benchmark 100 REST meeting create/get cycles + Blood DSP calls
  const restTimes = [];
  for (let i = 0; i < 40; i++) {
    const s = performance.now();
    const r = await fetch(`${BASE_URL}/api/meetings`, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        Authorization: `Bearer ${token}`,
      },
      body: JSON.stringify({ title: `Bench ${i}` }),
    });
    await r.json();
    restTimes.push(performance.now() - s);
  }

  // Benchmark Blood DSP PCM16 endpoint (50 frames)
  const samples = Array.from({ length: 320 }, (_, i) => (i % 16 < 8 ? 6000 : -6000));
  const dspTimes = [];
  for (let i = 0; i < 50; i++) {
    const s = performance.now();
    const r = await fetch(`${BASE_URL}/api/audio/analyze`, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        Authorization: `Bearer ${token}`,
      },
      body: JSON.stringify({ samples }),
    });
    await r.json();
    dspTimes.push(performance.now() - s);
  }

  // Benchmark WebSocket signaling ping RTT (100 pings)
  const wsRtts = [];
  await new Promise((resolve, reject) => {
    const ws = new WebSocket(`ws://127.0.0.1:${PORT}/ws/global?token=${encodeURIComponent(token)}`);
    let sent = 0;
    let lastTs = 0;
    ws.on('open', () => {
      lastTs = performance.now();
      ws.send(JSON.stringify({ type: 'ping', ts: lastTs }));
    });
    ws.on('message', (buf) => {
      const m = JSON.parse(buf.toString());
      if (m.type === 'pong') {
        wsRtts.push(performance.now() - lastTs);
        sent++;
        if (sent >= 100) {
          ws.close();
          resolve();
        } else {
          lastTs = performance.now();
          ws.send(JSON.stringify({ type: 'ping', ts: lastTs }));
        }
      }
    });
    ws.on('error', reject);
  });

  const avg = (arr) => +(arr.reduce((a, b) => a + b, 0) / arr.length).toFixed(3);
  const p95 = (arr) => {
    const s = [...arr].sort((a, b) => a - b);
    return +s[Math.floor(s.length * 0.95)].toFixed(3);
  };

  const metrics = {
    binary: BIN,
    startup_ms: +startupMs.toFixed(2),
    rest_create_meeting_avg_ms: avg(restTimes),
    rest_create_meeting_p95_ms: p95(restTimes),
    blood_dsp_avg_ms: avg(dspTimes),
    blood_dsp_p95_ms: p95(dspTimes),
    ws_ping_avg_ms: avg(wsRtts),
    ws_ping_p95_ms: p95(wsRtts),
    meetings_created: restTimes.length,
    dsp_frames_analyzed: dspTimes.length,
    ws_pings_acked: wsRtts.length,
  };
  if (process.env.DUET_BENCH_OUT) {
    fs.writeFileSync(process.env.DUET_BENCH_OUT, JSON.stringify(metrics, null, 2));
  }
  if (process.env.DUET_DETERMINISTIC === '1') {
    console.log(JSON.stringify({
      ok: true,
      meetings_created: metrics.meetings_created,
      dsp_frames_analyzed: metrics.dsp_frames_analyzed,
      ws_pings_acked: metrics.ws_pings_acked,
    }));
  } else {
    console.log(JSON.stringify(metrics, null, 2));
  }
} finally {
  server.kill('SIGTERM');
}
