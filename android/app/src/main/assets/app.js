'use strict';

const $ = (id) => document.getElementById(id);
const show = (id, yes) => {
  const el = typeof id === 'string' ? $(id) : id;
  if (el) el.hidden = !yes;
};

function toast(msg, ms = 3200) {
  const el = $('toastBar');
  el.textContent = msg;
  el.hidden = false;
  clearTimeout(toast._t);
  toast._t = setTimeout(() => {
    el.hidden = true;
  }, ms);
}

// ============================================================================
// CONFIGURATION & STATE
// ============================================================================
const defaultServerUrl = () => {
  const saved = localStorage.getItem('duet_server_url');
  if (saved) return saved.replace(/\/+$/, '');
  if (location.protocol.startsWith('http') && location.hostname !== 'appassets.androidplatform.net') {
    return location.origin;
  }
  return 'http://127.0.0.1:8443';
};

const state = {
  serverUrl: defaultServerUrl(),
  token: localStorage.getItem('duet_token') || '',
  user: JSON.parse(localStorage.getItem('duet_user') || 'null'),
  settings: Object.assign(
    {
      theme: 'dark',
      hd_video: true,
      mirror_self: true,
      echo_cancellation: true,
      noise_suppression: true,
      waiting_room_default: true,
      mute_default: false,
      notifications_enabled: true,
      audio_output: 'speaker',
      mic_id: '',
      cam_id: '',
      speaker_id: '',
    },
    JSON.parse(localStorage.getItem('duet_settings') || '{}')
  ),
  globalWs: null,
  activeChannelId: 'general',
  channels: [],
  contacts: [],
  meetings: [],
  history: [],
  recordings: [],
  incomingInvite: null,
};

function applyTheme() {
  const t = state.settings.theme === 'light' ? 'light' : 'dark';
  document.documentElement.setAttribute('data-theme', t);
  if ($('setThemeLight')) $('setThemeLight').checked = t === 'light';
}
applyTheme();

async function api(path, opts = {}) {
  const url = state.serverUrl + path;
  const headers = Object.assign({}, opts.headers || {});
  if (state.token) headers['Authorization'] = 'Bearer ' + state.token;
  if (opts.json !== undefined) {
    headers['Content-Type'] = 'application/json';
    opts.body = JSON.stringify(opts.json);
    delete opts.json;
  }
  const res = await fetch(url, Object.assign({}, opts, { headers }));
  const text = await res.text();
  let data = null;
  try {
    data = text ? JSON.parse(text) : {};
  } catch {
    data = { raw: text };
  }
  if (!res.ok) {
    throw new Error(data?.error || `HTTP ${res.status}`);
  }
  return data;
}

// ============================================================================
// LEGACY ZOOM / JITSI HELPERS & ANDROID BRIDGE FALLBACKS
// ============================================================================
function joinTarget(raw) {
  const input = raw.trim();
  let id = input.replace(/[\s-]/g, '');
  let pwd = '';
  if (!/^\d{9,11}$/.test(id)) {
    let u;
    try {
      u = new URL(input);
    } catch {
      return null;
    }
    if (u.protocol !== 'https:' || u.username || u.password || u.port) return null;
    if (u.hostname === 'meet.jit.si' && /^\/[a-z0-9_-]{4,160}\/?$/i.test(u.pathname)) {
      return u.origin + u.pathname;
    }
    if (!/(^|\.)zoom\.(us|com)$/i.test(u.hostname)) return null;
    const m = u.pathname.match(/^\/(?:j\/|wc\/join\/|wc\/|w\/)(\d{9,11})(?:\/join)?\/?$/);
    if (!m) return null;
    id = m[1];
    pwd = u.searchParams.get('pwd') || '';
  }
  const url = new URL('https://app.zoom.us/wc/' + id + '/join');
  if (pwd) url.searchParams.set('pwd', pwd);
  return url.href;
}

async function packCode(op, body) {
  if (window.Mobile && typeof window.Mobile.code === 'function') {
    const out = window.Mobile.code(op, body);
    if (!out) throw new Error('Invalid Duet code.');
    return out;
  }
  // Browser fallback using CompressionStream('deflate-raw') + base64url
  if (op === 'pack') {
    const cs = new CompressionStream('deflate-raw');
    const w = cs.writable.getWriter();
    await w.write(new TextEncoder().encode(body));
    await w.close();
    const buf = new Uint8Array(await new Response(cs.readable).arrayBuffer());
    let bin = '';
    for (const b of buf) bin += String.fromCharCode(b);
    return 'duet1.' + btoa(bin).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
  }
  if (!body.startsWith('duet1.')) throw new Error('Invalid Duet code.');
  const b64 = body.slice(6).replace(/-/g, '+').replace(/_/g, '/');
  const bin = atob(b64);
  const bytes = Uint8Array.from(bin, (c) => c.charCodeAt(0));
  const ds = new DecompressionStream('deflate-raw');
  const w = ds.writable.getWriter();
  await w.write(bytes);
  await w.close();
  return await new Response(ds.readable).text();
}

function addCalendarInvite(link, startMs, endMs, title = 'DUET Meeting') {
  if (window.Mobile && typeof window.Mobile.calendar === 'function') {
    try {
      window.Mobile.calendar(link, startMs, endMs, title);
      return;
    } catch {
      // fallback to 2-arg signature
      window.Mobile.calendar(link, startMs, endMs);
      return;
    }
  }
  // Browser fallback: download .ics if meeting code, else generate client-side ICS
  const fmt = (ms) => new Date(ms).toISOString().replace(/[-:]/g, '').replace(/\.\d{3}Z$/, 'Z');
  const ics = [
    'BEGIN:VCALENDAR',
    'VERSION:2.0',
    'PRODID:-//DUET//Video Conferencing//EN',
    'BEGIN:VEVENT',
    `UID:${crypto.randomUUID()}@duet.calls`,
    `DTSTAMP:${fmt(Date.now())}`,
    `DTSTART:${fmt(startMs)}`,
    `DTEND:${fmt(endMs)}`,
    `SUMMARY:${title}`,
    `DESCRIPTION:Join meeting: ${link}`,
    `LOCATION:${link}`,
    'END:VEVENT',
    'END:VCALENDAR',
  ].join('\r\n');
  const a = document.createElement('a');
  a.href = URL.createObjectURL(new Blob([ics], { type: 'text/calendar' }));
  a.download = 'duet-invite.ics';
  a.click();
}

// ============================================================================
// NAVIGATION & AUTHENTICATION
// ============================================================================
const navTitles = {
  home: 'Home',
  meetings: 'Meetings',
  calendar: 'Calendar',
  chat: 'Team Chat',
  contacts: 'Contacts',
  recordings: 'Recordings',
  settings: 'Settings',
};

function switchView(view) {
  for (const el of document.querySelectorAll('.view')) el.hidden = el.id !== 'view-' + view;
  for (const b of document.querySelectorAll('[data-nav]')) {
    b.classList.toggle('active', b.dataset.nav === view);
  }
  $('pageTitle').textContent = navTitles[view] || 'DUET';
  if (view === 'meetings') refreshMeetingsAndHistory();
  if (view === 'calendar') renderCalendar();
  if (view === 'chat') loadChannelsAndMessages();
  if (view === 'contacts') loadContacts();
  if (view === 'recordings') loadRecordings();
  if (view === 'settings') populateSettingsUI();
}

for (const btn of document.querySelectorAll('[data-nav]')) {
  btn.onclick = () => switchView(btn.dataset.nav);
}
for (const btn of document.querySelectorAll('[data-goto]')) {
  btn.onclick = () => switchView(btn.dataset.goto);
}

let authMode = 'login';
function setAuthMode(mode) {
  authMode = mode;
  $('tabLogin').classList.toggle('active', mode === 'login');
  $('tabRegister').classList.toggle('active', mode === 'register');
  $('tabGuest').classList.toggle('active', mode === 'guest');
  show('googleAuthWrap', mode !== 'guest');
  show('authNameWrap', mode === 'register' || mode === 'guest');
  show('authEmailWrap', mode !== 'guest');
  show('authPassWrap', mode !== 'guest');
  $('authSubmit').textContent =
    mode === 'login' ? 'Sign In' : mode === 'register' ? 'Create Account' : 'Continue as Guest';
  $('authErr').textContent = '';
}
$('tabLogin').onclick = () => setAuthMode('login');
$('tabRegister').onclick = () => setAuthMode('register');
$('tabGuest').onclick = () => setAuthMode('guest');

function setGoogleLoading(loading) {
  const btn = $('googleSignInBtn');
  if (!btn) return;
  btn.disabled = loading;
  btn.querySelector('.google-g-icon').hidden = loading;
  btn.querySelector('.google-btn-spinner').hidden = !loading;
  $('googleBtnLabel').textContent = loading ? 'Signing in with Google…' : 'Continue with Google';
}

async function finishAuthSession(res) {
  state.token = res.token;
  state.user = res.user;
  localStorage.setItem('duet_token', state.token);
  localStorage.setItem('duet_user', JSON.stringify(state.user));
  show('authScreen', false);
  await bootstrapWorkspace();
}

function generateOAuthNonce() {
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);
  return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
}

async function loadGoogleGisScript() {
  if (window.google?.accounts?.id) return;
  await new Promise((resolve, reject) => {
    const s = document.createElement('script');
    s.src = 'https://accounts.google.com/gsi/client';
    s.async = true;
    s.onload = resolve;
    s.onerror = () => reject(new Error('Unable to load Google Identity Services (check network/ad-blocker).'));
    document.head.appendChild(s);
  });
}

$('googleSignInBtn').onclick = async () => {
  $('authErr').textContent = '';
  const srv = $('authServerUrl').value.trim().replace(/\/+$/, '');
  if (srv) {
    state.serverUrl = srv;
    localStorage.setItem('duet_server_url', srv);
  }
  if (navigator.onLine === false) {
    $('authErr').textContent = 'You appear to be offline. Connect to the internet to continue with Google.';
    return;
  }

  setGoogleLoading(true);
  try {
    const cfg = await api('/api/auth/google/config');
    if (!cfg.configured || !cfg.web_client_id) {
      throw new Error(
        'Google OAuth is not configured on this server yet (set DUET_GOOGLE_CLIENT_ID). Use Email/Password or Guest login, or configure Google Cloud OAuth.'
      );
    }

    // 1. Native Android Credential Manager flow
    if (window.Mobile?.hasNativeGoogleSignIn?.()) {
      const nonce = generateOAuthNonce();
      window.__duetOnGoogleAuthResult = async (res) => {
        try {
          if (!res || res.cancelled) {
            $('authErr').textContent = 'Google sign-in was cancelled.';
            return;
          }
          if (!res.ok || !res.id_token) {
            $('authErr').textContent = res.error || 'Google authentication failed.';
            return;
          }
          const session = await api('/api/auth/google', {
            method: 'POST',
            json: { id_token: res.id_token, nonce },
          });
          await finishAuthSession(session);
        } catch (err) {
          $('authErr').textContent = err.message;
        } finally {
          setGoogleLoading(false);
        }
      };
      window.Mobile.startGoogleSignIn(cfg.web_client_id, nonce);
      return;
    }

    // 2. Browser OAuth 2.0 Authorization Code + PKCE flow
    if (cfg.pkce_redirect_enabled) {
      const startUrl = `${state.serverUrl}/api/auth/google/start?origin=${encodeURIComponent(location.origin)}`;
      const popup = window.open(startUrl, 'duetGoogleOAuth', 'width=500,height=640');
      if (!popup) {
        location.href = startUrl;
        return;
      }
      await new Promise((resolve) => {
        let settled = false;
        const cleanup = () => {
          window.removeEventListener('message', onMsg);
          clearInterval(timer);
        };
        const onMsg = async (ev) => {
          if (ev.data?.type !== 'duet_google_oauth' || settled) return;
          settled = true;
          cleanup();
          const p = ev.data.payload || {};
          if (p.ok && p.token) {
            await finishAuthSession(p);
          } else if (p.cancelled) {
            $('authErr').textContent = 'Google sign-in was cancelled.';
          } else {
            $('authErr').textContent = p.error || 'Google sign-in failed.';
          }
          resolve();
        };
        window.addEventListener('message', onMsg);
        const timer = setInterval(() => {
          if (popup.closed && !settled) {
            settled = true;
            cleanup();
            $('authErr').textContent = 'Google sign-in was cancelled.';
            resolve();
          }
        }, 400);
      });
      setGoogleLoading(false);
      return;
    }

    // 3. Fallback: Google Identity Services (Web Client ID without client_secret)
    await loadGoogleGisScript();
    const nonce = generateOAuthNonce();
    await new Promise((resolve) => {
      let handled = false;
      window.google.accounts.id.initialize({
        client_id: cfg.web_client_id,
        nonce,
        callback: async (resp) => {
          if (handled) return;
          handled = true;
          try {
            const session = await api('/api/auth/google', {
              method: 'POST',
              json: { id_token: resp.credential, nonce },
            });
            await finishAuthSession(session);
          } catch (err) {
            $('authErr').textContent = err.message;
          } finally {
            resolve();
          }
        },
      });
      window.google.accounts.id.prompt((notif) => {
        if ((notif.isNotDisplayed() || notif.isSkippedMoment() || notif.isDismissedMoment()) && !handled) {
          handled = true;
          $('authErr').textContent =
            'Google One Tap was dismissed or unavailable here. Enable DUET_GOOGLE_CLIENT_SECRET for standard OAuth popup sign-in.';
          resolve();
        }
      });
    });
    setGoogleLoading(false);
  } catch (err) {
    $('authErr').textContent = err.message || 'Unable to connect to Google authentication.';
    setGoogleLoading(false);
  }
};

$('authForm').onsubmit = async (e) => {
  e.preventDefault();
  $('authErr').textContent = '';
  const srv = $('authServerUrl').value.trim().replace(/\/+$/, '');
  if (srv) {
    state.serverUrl = srv;
    localStorage.setItem('duet_server_url', srv);
  }
  try {
    let res;
    if (authMode === 'login') {
      res = await api('/api/auth/login', {
        method: 'POST',
        json: { email: $('authEmail').value, password: $('authPass').value },
      });
    } else if (authMode === 'register') {
      res = await api('/api/auth/register', {
        method: 'POST',
        json: {
          display_name: $('authName').value,
          email: $('authEmail').value,
          password: $('authPass').value,
        },
      });
    } else {
      res = await api('/api/auth/guest', {
        method: 'POST',
        json: { display_name: $('authName').value || 'Guest' },
      });
    }
    await finishAuthSession(res);
  } catch (err) {
    $('authErr').textContent = err.message;
  }
};

function applyAvatarElement(el, user, initial, color) {
  el.style.background = color;
  el.replaceChildren();
  const url = user?.avatar_url;
  if (typeof url === 'string' && url.startsWith('https://')) {
    const img = document.createElement('img');
    img.src = url;
    img.alt = user.display_name || '';
    img.referrerPolicy = 'no-referrer';
    img.onerror = () => {
      el.replaceChildren();
      el.textContent = initial;
    };
    el.appendChild(img);
  } else {
    el.textContent = initial;
  }
}

function updateProfileUI() {
  const u = state.user || { display_name: 'Guest', email: '', personal_meeting_id: '--- --- ----', status: 'available' };
  const initial = (u.display_name || 'D')[0].toUpperCase();
  const color = u.avatar_color || '#81efcc';
  for (const el of [$('railAvatar'), $('homeAvatar')]) {
    applyAvatarElement(el, u, initial, color);
  }
  $('railName').textContent = u.display_name || 'Guest';
  $('homeUserName').textContent = u.display_name || 'Guest';
  const providerTag =
    u.auth_provider === 'google' ? ' · Google' : u.auth_provider === 'linked' ? ' · Google Linked' : '';
  $('homeUserEmail').textContent = (u.email || 'Guest session') + providerTag;
  $('homePmiNumber').textContent = u.personal_meeting_id || '--- --- ----';
  $('homeStatusSelect').value = u.status || 'available';
  $('railStatusDot').className = 'status-dot ' + (u.status || 'available');
  $('railStatusText').textContent =
    u.status === 'in_meeting' ? 'In a meeting' : u.status === 'dnd' ? 'Do not disturb' : 'Available';
  $('joinDisplayName').value = u.display_name || 'Guest';
  $('d1Name').value = u.display_name || 'Guest';
  $('setDisplayName').value = u.display_name || '';
  $('setServerUrl').value = state.serverUrl;
}

$('homeStatusSelect').onchange = async () => {
  const st = $('homeStatusSelect').value;
  if (state.user && !state.user.is_guest) {
    try {
      state.user = await api('/api/profile', { method: 'PATCH', json: { status: st } });
      localStorage.setItem('duet_user', JSON.stringify(state.user));
    } catch (e) {
      toast(e.message);
    }
  } else if (state.user) {
    state.user.status = st;
  }
  updateProfileUI();
};

// ============================================================================
// GLOBAL WEBSOCKET (Presence, Team Chat, Incoming Calls)
// ============================================================================
function connectGlobalWs() {
  if (!state.token) return;
  if (state.globalWs) {
    try {
      state.globalWs.close();
    } catch {}
  }
  const wsUrl = state.serverUrl.replace(/^http/, 'ws') + '/ws/global?token=' + encodeURIComponent(state.token);
  const ws = new WebSocket(wsUrl);
  state.globalWs = ws;

  ws.onopen = () => {
    $('connPill').classList.add('ok');
    $('connText').textContent = 'Connected';
  };
  ws.onclose = () => {
    $('connPill').classList.remove('ok');
    $('connText').textContent = 'Reconnecting…';
    if (state.token) setTimeout(connectGlobalWs, 2500);
  };
  ws.onmessage = (e) => {
    let msg;
    try {
      msg = JSON.parse(e.data);
    } catch {
      return;
    }
    if (msg.type === 'chat_message') {
      const m = msg.message;
      if (m.channel_id === state.activeChannelId && !$('view-chat').hidden) {
        appendTeamChatMessage(m);
      } else {
        const badge = $('chatUnreadBadge');
        const next = (Number(badge.textContent) || 0) + 1;
        badge.textContent = next;
        badge.hidden = false;
      }
    } else if (msg.type === 'presence_update') {
      const c = state.contacts.find((x) => x.contact_user_id === msg.user_id);
      if (c) {
        c.status = msg.status;
        renderContacts();
      }
    } else if (msg.type === 'incoming_call') {
      if (!state.settings.notifications_enabled) return;
      state.incomingInvite = msg;
      $('incCallFrom').textContent = msg.from_name || 'Colleague';
      $('incCallTitle').textContent = `${msg.title || 'DUET Call'} (${msg.meeting_code})`;
      show('incomingCallToast', true);
    }
  };
}

$('incDeclineBtn').onclick = () => {
  state.incomingInvite = null;
  show('incomingCallToast', false);
};
$('incAcceptBtn').onclick = () => {
  const inv = state.incomingInvite;
  state.incomingInvite = null;
  show('incomingCallToast', false);
  if (inv) joinDuetMeeting(inv.meeting_code, '', state.user?.display_name || 'Guest', false);
};

// ============================================================================
// HOME & DASHBOARD WORKFLOWS
// ============================================================================
function startClock() {
  const tick = () => {
    const now = new Date();
    $('liveClock').textContent = now.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
    $('liveDate').textContent = now.toLocaleDateString([], { weekday: 'long', month: 'short', day: 'numeric' });
  };
  tick();
  setInterval(tick, 15000);
}

async function createAndEnterMeeting({ title, usePmi = false, shareImmediately = false }) {
  try {
    const data = await api('/api/meetings', {
      method: 'POST',
      json: {
        title: title || `${state.user?.display_name || 'DUET'}'s Meeting`,
        use_pmi: usePmi,
        waiting_room: !!state.settings.waiting_room_default,
        mute_on_entry: !!state.settings.mute_default,
        allow_recording: true,
      },
    });
    await refreshMeetingsAndHistory();
    await joinDuetMeeting(data.meeting.meeting_code, '', state.user?.display_name || 'Guest', shareImmediately);
  } catch (err) {
    toast(err.message);
  }
}

$('actNewMeeting').onclick = () => createAndEnterMeeting({ title: 'Instant DUET Meeting' });
$('actShareScreen').onclick = () => createAndEnterMeeting({ title: 'Screen Share Session', shareImmediately: true });
$('startPmiBtn').onclick = () => createAndEnterMeeting({ title: `${state.user?.display_name}'s Personal Room`, usePmi: true });
$('copyPmiBtn').onclick = async () => {
  const code = state.user?.personal_meeting_id || '';
  if (!code) return;
  const link = `${state.serverUrl}/?join=${encodeURIComponent(code)}`;
  try {
    await navigator.clipboard.writeText(link);
    toast('Personal Meeting invite copied!');
  } catch {
    toast(`Meeting ID: ${code}`);
  }
};

function openModal(modalId) {
  show('modalBackdrop', true);
  show('joinModal', modalId === 'joinModal');
  show('scheduleModal', modalId === 'scheduleModal');
  $('joinError').textContent = '';
}
function closeModals() {
  show('modalBackdrop', false);
  show('joinModal', false);
  show('scheduleModal', false);
}
for (const b of document.querySelectorAll('.modal-close')) b.onclick = closeModals;

$('actJoinMeeting').onclick = () => openModal('joinModal');
$('topJoinQuickBtn').onclick = () => openModal('joinModal');

$('joinSubmitBtn').onclick = async () => {
  const raw = $('joinInput').value.trim();
  const passcode = $('joinPasscode').value;
  const name = $('joinDisplayName').value.trim() || state.user?.display_name || 'Guest';
  $('joinError').textContent = '';
  if (!raw) {
    $('joinError').textContent = 'Enter a DUET Meeting ID, link, Zoom ID, or Jitsi URL.';
    return;
  }

  // Check if external Zoom or Jitsi link first
  if (/zoom\.(us|com)/i.test(raw) || /meet\.jit\.si/i.test(raw)) {
    const ext = joinTarget(raw);
    if (ext) {
      closeModals();
      location.assign(ext);
      return;
    }
  }

  // Extract DUET meeting code from URL `?join=XXX` or raw digits
  let key = raw;
  try {
    const u = new URL(raw);
    if (u.searchParams.get('join')) key = u.searchParams.get('join');
  } catch {}

  try {
    // Verify if meeting exists on DUET server; if 9-11 digits not found on DUET, offer Zoom fallback hint
    await api('/api/meetings/' + encodeURIComponent(key));
    closeModals();
    await joinDuetMeeting(key, passcode, name, false);
  } catch {
    const zTarget = joinTarget(raw);
    if (zTarget && /^\d{9,11}$/.test(raw.replace(/[\s-]/g, ''))) {
      $('joinError').textContent = 'DUET meeting not found. Use Meetings -> Zoom & Jitsi to join a Zoom ID.';
    } else {
      $('joinError').textContent = 'DUET meeting not found. Check the ID or link.';
    }
  }
};

function openScheduleModal() {
  const d = new Date(Date.now() + 3600000);
  d.setMinutes(d.getMinutes() - d.getTimezoneOffset());
  $('schedWhen').value = d.toISOString().slice(0, 16);
  $('schedWaitRoom').checked = !!state.settings.waiting_room_default;
  $('schedMuteEntry').checked = !!state.settings.mute_default;
  openModal('scheduleModal');
}
$('actScheduleMeeting').onclick = openScheduleModal;
$('mtgNewBtn').onclick = openScheduleModal;
$('calScheduleBtn').onclick = openScheduleModal;
$('mtgInstantBtn').onclick = () => createAndEnterMeeting({ title: 'Instant DUET Meeting' });

$('schedSubmitBtn').onclick = async () => {
  const title = $('schedTitle').value.trim() || 'Scheduled DUET Meeting';
  const startVal = $('schedWhen').value;
  const mins = Number($('schedMins').value) || 30;
  const startIso = startVal ? new Date(startVal).toISOString() : new Date(Date.now() + 3600000).toISOString();
  try {
    await api('/api/meetings', {
      method: 'POST',
      json: {
        title,
        start_at: startIso,
        duration_min: mins,
        passcode: $('schedPasscode').value.trim() || null,
        waiting_room: $('schedWaitRoom').checked,
        mute_on_entry: $('schedMuteEntry').checked,
        host_only_share: $('schedHostShare').checked,
        allow_recording: $('schedAllowRec').checked,
      },
    });
    closeModals();
    toast('Meeting scheduled!');
    await refreshMeetingsAndHistory();
    renderCalendar();
  } catch (err) {
    toast(err.message);
  }
};

$('openAccountBtn').onclick = () => switchView('settings');
$('railProfileBtn').onclick = () => switchView('settings');
$('quickDirect1to1Btn').onclick = () => {
  switchView('meetings');
  selectMeetingSubtab('direct');
};
$('quickZoomWebBtn').onclick = () => location.assign('https://app.zoom.us/wc');
$('quickJitsiBtn').onclick = () => {
  switchView('meetings');
  selectMeetingSubtab('external');
  generateJitsiLink();
};

// ============================================================================
// MEETINGS, HISTORY, CALENDAR, EXTERNAL & DIRECT 1:1
// ============================================================================
function selectMeetingSubtab(tab) {
  for (const b of document.querySelectorAll('.subtab')) b.classList.toggle('active', b.dataset.mtab === tab);
  for (const p of document.querySelectorAll('.mtab-pane')) p.hidden = p.id !== 'mtab-' + tab;
}
for (const b of document.querySelectorAll('.subtab')) {
  b.onclick = () => selectMeetingSubtab(b.dataset.mtab);
}

async function refreshMeetingsAndHistory() {
  if (!state.token) return;
  try {
    const [mRes, hRes] = await Promise.all([api('/api/meetings'), api('/api/history')]);
    state.meetings = mRes.meetings || [];
    state.history = hRes.history || [];
    renderMeetingsLists();
  } catch {}
}

function renderMeetingsLists() {
  const activeOrSched = state.meetings.filter((m) => m.status !== 'ended');
  const homeUp = $('homeUpcomingList');
  const mtgList = $('meetingsList');
  const makeRow = (m) => {
    const div = document.createElement('div');
    div.className = 'list-row';
    const dt = new Date(m.start_at).toLocaleString([], { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' });
    div.innerHTML = `
      <div class="list-row-main">
        <div class="list-row-title">${escapeHtml(m.title)}</div>
        <div class="list-row-sub">ID: ${m.meeting_code} · ${dt} · ${m.duration_min}m ${m.waiting_room ? '· Waiting Room' : ''}</div>
      </div>
      <div class="row-actions">
        <button class="btn xs" data-copy="${m.meeting_code}">Copy</button>
        <button class="btn xs" data-cal="${m.meeting_code}">Calendar</button>
        <button class="btn primary xs" data-start="${m.meeting_code}">Start</button>
      </div>`;
    div.querySelector('[data-start]').onclick = () => joinDuetMeeting(m.meeting_code, '', state.user?.display_name || 'Guest', false);
    div.querySelector('[data-copy]').onclick = async () => {
      const link = `${state.serverUrl}/?join=${encodeURIComponent(m.meeting_code)}`;
      try { await navigator.clipboard.writeText(link); toast('Invite link copied!'); } catch { toast(link); }
    };
    div.querySelector('[data-cal]').onclick = () => {
      const startMs = Date.parse(m.start_at) || Date.now();
      addCalendarInvite(`${state.serverUrl}/?join=${m.meeting_code}`, startMs, startMs + m.duration_min * 60000, m.title);
    };
    return div;
  };

  homeUp.replaceChildren();
  mtgList.replaceChildren();
  if (!activeOrSched.length) {
    homeUp.innerHTML = '<div class="muted">No upcoming meetings scheduled.</div>';
    mtgList.innerHTML = '<div class="muted">No upcoming meetings. Click Schedule Meeting to create one.</div>';
  } else {
    activeOrSched.slice(0, 4).forEach((m) => homeUp.append(makeRow(m)));
    activeOrSched.forEach((m) => mtgList.append(makeRow(m)));
  }

  const homeRec = $('homeRecentList');
  const histList = $('historyList');
  homeRec.replaceChildren();
  histList.replaceChildren();
  if (!state.history.length) {
    homeRec.innerHTML = '<div class="muted">No recent calls yet.</div>';
    histList.innerHTML = '<div class="muted">Call history is empty.</div>';
  } else {
    const mkHist = (h) => {
      const d = document.createElement('div');
      d.className = 'list-row';
      d.innerHTML = `
        <div class="list-row-main">
          <div class="list-row-title">${escapeHtml(h.title)}</div>
          <div class="list-row-sub">ID: ${h.meeting_code} · ${h.role} · ${new Date(h.joined_at).toLocaleString()}</div>
        </div>
        <button class="btn xs">Rejoin</button>`;
      d.querySelector('button').onclick = () => joinDuetMeeting(h.meeting_code, '', state.user?.display_name || 'Guest', false);
      return d;
    };
    state.history.slice(0, 4).forEach((h) => homeRec.append(mkHist(h)));
    state.history.forEach((h) => histList.append(mkHist(h)));
  }
}

function renderCalendar() {
  const filterDate = $('calDateFilter').value;
  const box = $('calendarAgenda');
  box.replaceChildren();
  const list = state.meetings.filter((m) => {
    if (!filterDate) return true;
    return m.start_at.slice(0, 10) === filterDate;
  });
  if (!list.length) {
    box.innerHTML = '<div class="card muted">No events for the selected date.</div>';
    return;
  }
  for (const m of list) {
    const row = document.createElement('div');
    row.className = 'card list-row';
    const d = new Date(m.start_at);
    row.innerHTML = `
      <div class="list-row-main">
        <div class="list-row-title">${escapeHtml(m.title)}</div>
        <div class="list-row-sub">${d.toLocaleString()} · ${m.duration_min} min · ID: ${m.meeting_code}</div>
      </div>
      <div class="row-actions">
        <a class="btn sm" href="${state.serverUrl}/api/meetings/${encodeURIComponent(m.meeting_code)}/ics" target="_blank">.ics</a>
        <button class="btn primary sm">Join</button>
      </div>`;
    row.querySelector('button').onclick = () => joinDuetMeeting(m.meeting_code, '', state.user?.display_name || 'Guest', false);
    box.append(row);
  }
}
$('calDateFilter').onchange = renderCalendar;
$('calShowAllBtn').onclick = () => {
  $('calDateFilter').value = '';
  renderCalendar();
};

// Zoom & Jitsi legacy controls
$('extZoomJoinBtn').onclick = () => {
  const t = joinTarget($('extZoomInput').value);
  if (!t) return toast('Enter a valid 9–11 digit Zoom ID or zoom.us link');
  location.assign(t);
};
$('extZoomHomeBtn').onclick = () => location.assign('https://app.zoom.us/wc');
function generateJitsiLink() {
  const hex = Array.from(crypto.getRandomValues(new Uint8Array(16)), (n) => n.toString(16).padStart(2, '0')).join('');
  const url = 'https://meet.jit.si/Duet' + hex;
  $('extJitsiLink').value = url;
  $('extJitsiOpenBtn').href = url;
}
generateJitsiLink();
$('extJitsiNewBtn').onclick = generateJitsiLink;
$('extJitsiCopyBtn').onclick = async () => {
  try { await navigator.clipboard.writeText($('extJitsiLink').value); toast('Jitsi link copied'); } catch {}
};
$('extJitsiCalBtn').onclick = () => {
  const start = Date.now() + 3600000;
  addCalendarInvite($('extJitsiLink').value, start, start + 1800000, 'Duet Jitsi Meeting');
};

// ============================================================================
// PRESERVED DIRECT 1:1 OFFLINE WEBRTC (duet1. codes)
// ============================================================================
let d1Pc, d1Dc, d1Role, d1Mic, d1Cam, d1Audio, d1Video, d1RemoteStream, d1Epoch = 0;
function d1End(msg = '') {
  d1Epoch++;
  if (d1Pc) { try { d1Pc.close(); } catch {} }
  d1Pc = d1Dc = d1Audio = d1Video = undefined;
  for (const t of [d1Mic, d1Cam]) if (t) t.stop();
  d1Mic = d1Cam = undefined;
  $('d1Mic').textContent = 'Mic off';
  $('d1Cam').textContent = 'Camera off';
  $('d1Self').srcObject = null;
  $('d1Remote').srcObject = null;
  show('d1Self', false);
  show('d1Remote', false);
  show('d1Leave', false);
  show('d1Pair', false);
  show('d1Chat', false);
  show('d1Lobby', true);
  $('d1Messages').replaceChildren();
  $('d1Note').textContent = msg;
}
async function d1Toggle(kind) {
  const cur = kind === 'mic' ? d1Mic : d1Cam;
  let next;
  if (!cur) {
    const s = await navigator.mediaDevices.getUserMedia(kind === 'mic' ? { audio: true } : { video: { width: { ideal: 640 }, height: { ideal: 360 } } });
    next = s.getTracks()[0];
  }
  const sender = kind === 'mic' ? d1Audio : d1Video;
  if (sender) await sender.replaceTrack(next || null);
  if (cur) cur.stop();
  if (kind === 'mic') d1Mic = next; else d1Cam = next;
  $('d1Mic').textContent = d1Mic ? 'Mic on' : 'Mic off';
  $('d1Cam').textContent = d1Cam ? 'Camera on' : 'Camera off';
  $('d1Self').srcObject = d1Cam ? new MediaStream([d1Cam]) : null;
  show('d1Self', !!d1Cam);
}
$('d1Mic').onclick = () => d1Toggle('mic').catch((e) => ($('d1Note').textContent = e.message));
$('d1Cam').onclick = () => d1Toggle('cam').catch((e) => ($('d1Note').textContent = e.message));
$('d1Leave').onclick = () => {
  if (d1Dc?.readyState === 'open') d1Dc.send(JSON.stringify({ bye: true }));
  d1End();
};
$('d1Cancel').onclick = () => d1End();

function d1SetupDc(c, p) {
  d1Dc = c;
  c.onopen = () => {
    if (d1Pc !== p) return;
    show('d1Pair', false);
    show('d1Chat', true);
    show('d1Leave', true);
    $('d1Note').textContent = 'Direct 1:1 connected!';
  };
  c.onclose = () => { if (d1Pc === p) d1End('Direct call ended.'); };
  c.onmessage = (e) => {
    try {
      const o = JSON.parse(e.data);
      if (o.bye) return d1End('Peer ended call.');
      if (o.text) {
        const div = document.createElement('div');
        div.className = 'chat-bubble';
        div.textContent = o.text;
        $('d1Messages').append(div);
      }
    } catch {}
  };
}
$('d1ChatForm').onsubmit = (e) => {
  e.preventDefault();
  const t = $('d1Msg').value.trim();
  if (!t || d1Dc?.readyState !== 'open') return;
  d1Dc.send(JSON.stringify({ text: t }));
  const div = document.createElement('div');
  div.className = 'chat-bubble mine';
  div.textContent = t;
  $('d1Messages').append(div);
  $('d1Msg').value = '';
};

function d1InitPc() {
  const p = (d1Pc = new RTCPeerConnection({
    iceServers: $('d1Internet').checked ? [{ urls: 'stun:stun.l.google.com:19302' }] : [],
  }));
  d1RemoteStream = new MediaStream();
  $('d1Remote').srcObject = d1RemoteStream;
  p.ontrack = (e) => {
    if (d1Pc === p) {
      d1RemoteStream.addTrack(e.track);
      show('d1Remote', true);
      $('d1Remote').play().catch(() => {});
    }
  };
  p.ondatachannel = (e) => { if (d1Pc === p) d1SetupDc(e.channel, p); };
  return p;
}

$('d1Create').onclick = async () => {
  try {
    d1Role = 'host';
    show('d1Lobby', false);
    show('d1Pair', true);
    show('d1OutBox', false);
    $('d1Step').textContent = 'Invite someone';
    $('d1Guide').textContent = 'Gathering ICE candidates…';
    const p = d1InitPc();
    d1SetupDc(p.createDataChannel('duet'), p);
    d1Audio = p.addTransceiver('audio', { direction: 'sendrecv' }).sender;
    d1Video = p.addTransceiver('video', { direction: 'sendrecv' }).sender;
    await d1Audio.replaceTrack(d1Mic || null);
    await d1Video.replaceTrack(d1Cam || null);
    await p.setLocalDescription(await p.createOffer());
    for (let i = 0; i < 60 && p.iceGatheringState !== 'complete' && p === d1Pc; i++) {
      await new Promise((r) => setTimeout(r, 100));
    }
    $('d1Out').value = await packCode('pack', JSON.stringify(p.localDescription));
    show('d1OutBox', true);
    show('d1InBox', true);
    $('d1InLabel').textContent = 'Reply code';
    $('d1Apply').textContent = 'Connect';
    $('d1Guide').textContent = 'Send this invite privately, then paste the guest reply below.';
  } catch (e) {
    $('d1Note').textContent = e.message;
  }
};
$('d1Join').onclick = () => {
  d1Role = 'guest';
  show('d1Lobby', false);
  show('d1Pair', true);
  show('d1OutBox', false);
  show('d1InBox', true);
  $('d1Step').textContent = 'Join a direct call';
  $('d1InLabel').textContent = 'Invite code';
  $('d1Apply').textContent = 'Create reply';
};
$('d1Copy').onclick = async () => {
  try { await navigator.clipboard.writeText($('d1Out').value); toast('Invite code copied'); } catch {}
};
$('d1Apply').onclick = async () => {
  try {
    const data = JSON.parse(await packCode('open', $('d1Incoming').value.trim()));
    const host = d1Role === 'host';
    const p = host ? d1Pc : d1InitPc();
    await p.setRemoteDescription(data);
    show('d1InBox', false);
    if (!host) {
      d1Audio = p.getTransceivers().find((x) => x.receiver.track.kind === 'audio').sender;
      d1Video = p.getTransceivers().find((x) => x.receiver.track.kind === 'video').sender;
      await d1Audio.replaceTrack(d1Mic || null);
      await d1Video.replaceTrack(d1Cam || null);
      await p.setLocalDescription(await p.createAnswer());
      for (let i = 0; i < 60 && p.iceGatheringState !== 'complete' && p === d1Pc; i++) {
        await new Promise((r) => setTimeout(r, 100));
      }
      $('d1Out').value = await packCode('pack', JSON.stringify(p.localDescription));
      show('d1OutBox', true);
      $('d1Guide').textContent = 'Send this reply back to your host.';
    }
  } catch (e) {
    $('d1Note').textContent = e.message;
  }
};

// ============================================================================
// TEAM CHAT & FILE SHARING
// ============================================================================
async function loadChannelsAndMessages() {
  $('chatUnreadBadge').hidden = true;
  $('chatUnreadBadge').textContent = '0';
  try {
    const res = await api('/api/chat/channels');
    state.channels = res.channels || [];
    const list = $('chatChannelList');
    list.replaceChildren();
    for (const ch of state.channels) {
      const b = document.createElement('button');
      b.className = 'channel-btn' + (ch.id === state.activeChannelId ? ' active' : '');
      b.textContent = ch.name;
      b.onclick = () => selectChannel(ch.id, ch.name);
      list.append(b);
    }
    await selectChannel(state.activeChannelId, state.channels.find((c) => c.id === state.activeChannelId)?.name || '# General');
  } catch {}
}

async function selectChannel(id, name) {
  state.activeChannelId = id;
  $('activeChannelTitle').textContent = name;
  for (const b of $('chatChannelList').children) {
    b.classList.toggle('active', b.textContent === name);
  }
  const res = await api(`/api/chat/channels/${encodeURIComponent(id)}/messages`);
  const box = $('teamChatMessages');
  box.replaceChildren();
  (res.messages || []).forEach(appendTeamChatMessage);
}

function appendTeamChatMessage(m) {
  const box = $('teamChatMessages');
  const mine = m.sender_id === state.user?.id;
  const div = document.createElement('div');
  div.className = 'chat-bubble' + (mine ? ' mine' : '');
  const time = new Date(m.created_at).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
  let fileHtml = '';
  if (m.file_id) {
    fileHtml = `<div class="mt-8"><a class="btn xs" href="${state.serverUrl}/api/files/${encodeURIComponent(m.file_id)}" target="_blank" rel="noopener">📎 ${escapeHtml(m.file_name || 'Download file')}</a></div>`;
  }
  div.innerHTML = `<div class="meta">${escapeHtml(m.sender_name)} · ${time}</div><div>${escapeHtml(m.body)}</div>${fileHtml}`;
  box.append(div);
  box.scrollTop = box.scrollHeight;
}

$('teamChatForm').onsubmit = (e) => {
  e.preventDefault();
  const body = $('teamChatInput').value.trim();
  if (!body || !state.globalWs || state.globalWs.readyState !== 1) return;
  state.globalWs.send(JSON.stringify({ type: 'send_chat', channel_id: state.activeChannelId, body }));
  $('teamChatInput').value = '';
};

$('teamChatAttachBtn').onclick = () => $('teamChatFile').click();
$('teamChatFile').onchange = async () => {
  const file = $('teamChatFile').files?.[0];
  if (!file) return;
  try {
    const fd = new FormData();
    fd.append('file', file);
    const res = await api('/api/files/upload', { method: 'POST', body: fd });
    state.globalWs?.send(
      JSON.stringify({
        type: 'send_chat',
        channel_id: state.activeChannelId,
        body: `Shared a file: ${res.file.original_name}`,
        file_id: res.file.id,
        file_name: res.file.original_name,
        file_size: res.file.size_bytes,
      })
    );
    toast('File sent!');
  } catch (err) {
    toast(err.message);
  } finally {
    $('teamChatFile').value = '';
  }
};

$('chatStartCallBtn').onclick = async () => {
  try {
    const data = await api('/api/meetings', {
      method: 'POST',
      json: { title: `Chat Call (${$('activeChannelTitle').textContent})`, waiting_room: false },
    });
    const code = data.meeting.meeting_code;
    state.globalWs?.send(
      JSON.stringify({
        type: 'send_chat',
        channel_id: state.activeChannelId,
        body: `Started a live video meeting: ${code} — Join at ${state.serverUrl}/?join=${code}`,
      })
    );
    await joinDuetMeeting(code, '', state.user?.display_name || 'Guest', false);
  } catch (e) {
    toast(e.message);
  }
};

// ============================================================================
// CONTACTS
// ============================================================================
async function loadContacts() {
  try {
    const res = await api('/api/contacts');
    state.contacts = res.contacts || [];
    renderContacts();
  } catch {}
}

function renderContacts() {
  const box = $('contactsList');
  box.replaceChildren();
  if (!state.contacts.length) {
    box.innerHTML = '<div class="muted">No contacts yet. Search the directory on the right to add people.</div>';
    return;
  }
  for (const c of state.contacts) {
    const row = document.createElement('div');
    row.className = 'list-row';
    row.innerHTML = `
      <div class="row-center list-row-main">
        <div class="avatar sm" style="background:${c.avatar_color}">${escapeHtml(c.display_name[0].toUpperCase())}</div>
        <div class="list-row-main">
          <div class="list-row-title">${escapeHtml(c.display_name)}</div>
          <div class="list-row-sub"><span class="status-dot ${c.status}"></span> ${c.status} · PMI ${c.personal_meeting_id}</div>
        </div>
      </div>
      <div class="row-actions">
        <button class="btn xs" data-msg>Chat</button>
        <button class="btn primary xs" data-call>Call</button>
        <button class="btn danger xs" data-rm>✕</button>
      </div>`;
    row.querySelector('[data-call]').onclick = async () => {
      const data = await api('/api/meetings', {
        method: 'POST',
        json: { title: `Call with ${c.display_name}`, waiting_room: false },
      });
      state.globalWs?.send(
        JSON.stringify({
          type: 'call_invite',
          to_user_id: c.contact_user_id,
          meeting_code: data.meeting.meeting_code,
          title: `Video call from ${state.user?.display_name}`,
        })
      );
      await joinDuetMeeting(data.meeting.meeting_code, '', state.user?.display_name || 'Guest', false);
    };
    row.querySelector('[data-msg]').onclick = async () => {
      const dm = await api('/api/chat/dm', {
        method: 'POST',
        json: { target_user_id: c.contact_user_id, target_name: c.display_name },
      });
      state.activeChannelId = dm.channel_id;
      switchView('chat');
    };
    row.querySelector('[data-rm]').onclick = async () => {
      await api('/api/contacts/' + encodeURIComponent(c.contact_user_id), { method: 'DELETE' });
      loadContacts();
    };
    box.append(row);
  }
}

$('contactSearchBtn').onclick = async () => {
  const q = $('contactSearchInput').value.trim();
  const res = await api('/api/users/search?q=' + encodeURIComponent(q));
  const box = $('contactSearchResults');
  box.replaceChildren();
  const users = res.users || [];
  if (!users.length) {
    box.innerHTML = '<div class="muted">No matching users found.</div>';
    return;
  }
  for (const u of users) {
    const row = document.createElement('div');
    row.className = 'list-row';
    row.innerHTML = `
      <div class="list-row-main">
        <div class="list-row-title">${escapeHtml(u.display_name)}</div>
        <div class="list-row-sub">${escapeHtml(u.email)} · PMI ${u.personal_meeting_id}</div>
      </div>
      <button class="btn primary xs">Add</button>`;
    row.querySelector('button').onclick = async () => {
      await api('/api/contacts', { method: 'POST', json: { contact_user_id: u.id } });
      toast(`Added ${u.display_name}`);
      loadContacts();
    };
    box.append(row);
  }
};

// ============================================================================
// RECORDINGS LIBRARY
// ============================================================================
async function loadRecordings() {
  try {
    const res = await api('/api/recordings');
    state.recordings = res.recordings || [];
    const box = $('recordingsList');
    box.replaceChildren();
    if (!state.recordings.length) {
      box.innerHTML = '<div class="muted">No recordings yet. Start a meeting and click Record to capture a session.</div>';
      return;
    }
    for (const r of state.recordings) {
      const row = document.createElement('div');
      row.className = 'list-row';
      const kb = Math.round(r.size_bytes / 1024);
      row.innerHTML = `
        <div class="list-row-main">
          <div class="list-row-title">${escapeHtml(r.meeting_title)}</div>
          <div class="list-row-sub">${new Date(r.created_at).toLocaleString()} · ${r.duration_sec}s · ${kb} KB · ${r.consent_count} consented</div>
        </div>
        <div class="row-actions">
          <button class="btn primary xs" data-play>▶ Play</button>
          <a class="btn xs" href="${state.serverUrl}/api/recordings/${encodeURIComponent(r.id)}/stream" download="duet-recording-${r.id}.webm">Download</a>
          <button class="btn danger xs" data-del>Delete</button>
        </div>`;
      row.querySelector('[data-play]').onclick = () => {
        $('recPlayerTitle').textContent = r.meeting_title;
        $('recPlayerVideo').src = `${state.serverUrl}/api/recordings/${encodeURIComponent(r.id)}/stream`;
        show('recPlayerCard', true);
      };
      row.querySelector('[data-del]').onclick = async () => {
        await api('/api/recordings/' + encodeURIComponent(r.id), { method: 'DELETE' });
        show('recPlayerCard', false);
        loadRecordings();
      };
      box.append(row);
    }
  } catch {}
}
$('refreshRecsBtn').onclick = loadRecordings;
$('recPlayerClose').onclick = () => {
  $('recPlayerVideo').pause();
  $('recPlayerVideo').src = '';
  show('recPlayerCard', false);
};

// ============================================================================
// SETTINGS (Audio/Video devices, Mic VU test, Camera preview, Theme, Profile)
// ============================================================================
let testMicStream, testMicCtx, testMicRaf, testCamStream;

async function populateSettingsUI() {
  $('setEchoCancel').checked = !!state.settings.echo_cancellation;
  $('setNoiseSupp').checked = !!state.settings.noise_suppression;
  $('setHdVideo').checked = !!state.settings.hd_video;
  $('setMirrorSelf').checked = !!state.settings.mirror_self;
  $('setWaitDefault').checked = !!state.settings.waiting_room_default;
  $('setMuteDefault').checked = !!state.settings.mute_default;
  $('setNotifEnabled').checked = !!state.settings.notifications_enabled;
  $('setThemeLight').checked = state.settings.theme === 'light';
  $('setDisplayName').value = state.user?.display_name || '';
  $('setServerUrl').value = state.serverUrl;

  if (navigator.mediaDevices?.enumerateDevices) {
    try {
      const devs = await navigator.mediaDevices.enumerateDevices();
      const fill = (sel, kind, fallback) => {
        sel.replaceChildren();
        const items = devs.filter((d) => d.kind === kind);
        if (!items.length) {
          const opt = document.createElement('option');
          opt.value = '';
          opt.textContent = fallback;
          sel.append(opt);
          return;
        }
        items.forEach((d, idx) => {
          const opt = document.createElement('option');
          opt.value = d.deviceId;
          opt.textContent = d.label || `${fallback} ${idx + 1}`;
          sel.append(opt);
        });
      };
      fill($('setMicSelect'), 'audioinput', 'Default Microphone');
      fill($('setCamSelect'), 'videoinput', 'Default Camera');
      fill($('setSpeakerSelect'), 'audiooutput', 'System Default Speaker');
      if (state.settings.mic_id) $('setMicSelect').value = state.settings.mic_id;
      if (state.settings.cam_id) $('setCamSelect').value = state.settings.cam_id;
      if (state.settings.speaker_id) $('setSpeakerSelect').value = state.settings.speaker_id;
    } catch {}
  }
}

$('setTestMicBtn').onclick = async () => {
  if (testMicStream) {
    cancelAnimationFrame(testMicRaf);
    testMicStream.getTracks().forEach((t) => t.stop());
    testMicStream = null;
    if (testMicCtx) { await testMicCtx.close(); testMicCtx = null; }
    $('setMicMeter').style.width = '0%';
    $('setTestMicBtn').textContent = 'Start Mic Test';
    return;
  }
  try {
    testMicStream = await navigator.mediaDevices.getUserMedia({ audio: true });
    testMicCtx = new (window.AudioContext || window.webkitAudioContext)();
    const src = testMicCtx.createMediaStreamSource(testMicStream);
    const analyser = testMicCtx.createAnalyser();
    analyser.fftSize = 256;
    src.connect(analyser);
    const buf = new Uint8Array(analyser.frequencyBinCount);
    $('setTestMicBtn').textContent = 'Stop Mic Test';
    const loop = () => {
      if (!testMicStream) return;
      analyser.getByteFrequencyData(buf);
      const avg = buf.reduce((a, b) => a + b, 0) / buf.length;
      $('setMicMeter').style.width = Math.min(100, Math.round((avg / 90) * 100)) + '%';
      testMicRaf = requestAnimationFrame(loop);
    };
    loop();
  } catch (e) {
    toast('Mic permission error: ' + e.message);
  }
};

$('setTestCamBtn').onclick = async () => {
  if (testCamStream) {
    testCamStream.getTracks().forEach((t) => t.stop());
    testCamStream = null;
    $('setCamPreview').srcObject = null;
    return;
  }
  try {
    testCamStream = await navigator.mediaDevices.getUserMedia({ video: true });
    $('setCamPreview').srcObject = testCamStream;
  } catch (e) {
    toast('Camera permission error: ' + e.message);
  }
};

$('themeToggleBtn').onclick = () => {
  state.settings.theme = state.settings.theme === 'dark' ? 'light' : 'dark';
  localStorage.setItem('duet_settings', JSON.stringify(state.settings));
  applyTheme();
};

$('setSaveBtn').onclick = async () => {
  state.settings.mic_id = $('setMicSelect').value;
  state.settings.cam_id = $('setCamSelect').value;
  state.settings.speaker_id = $('setSpeakerSelect').value;
  state.settings.echo_cancellation = $('setEchoCancel').checked;
  state.settings.noise_suppression = $('setNoiseSupp').checked;
  state.settings.hd_video = $('setHdVideo').checked;
  state.settings.mirror_self = $('setMirrorSelf').checked;
  state.settings.waiting_room_default = $('setWaitDefault').checked;
  state.settings.mute_default = $('setMuteDefault').checked;
  state.settings.notifications_enabled = $('setNotifEnabled').checked;
  state.settings.theme = $('setThemeLight').checked ? 'light' : 'dark';
  localStorage.setItem('duet_settings', JSON.stringify(state.settings));
  applyTheme();

  const newSrv = $('setServerUrl').value.trim().replace(/\/+$/, '');
  if (newSrv && newSrv !== state.serverUrl) {
    state.serverUrl = newSrv;
    localStorage.setItem('duet_server_url', newSrv);
    connectGlobalWs();
  }
  const newName = $('setDisplayName').value.trim();
  if (state.user && !state.user.is_guest) {
    try {
      state.user = await api('/api/profile', {
        method: 'PATCH',
        json: {
          display_name: newName || state.user.display_name,
          settings_json: JSON.stringify(state.settings),
        },
      });
      localStorage.setItem('duet_user', JSON.stringify(state.user));
    } catch {}
  } else if (state.user && newName) {
    state.user.display_name = newName;
  }
  updateProfileUI();
  $('setFeedback').textContent = 'Settings saved.';
  toast('Settings saved');
};

$('setSignOutBtn').onclick = async () => {
  if (state.token) {
    try { await api('/api/auth/logout', { method: 'POST' }); } catch {}
  }
  try { window.Mobile?.signOutGoogle?.(); } catch {}
  localStorage.removeItem('duet_token');
  localStorage.removeItem('duet_user');
  state.token = '';
  state.user = null;
  if (state.globalWs) state.globalWs.close();
  $('authErr').textContent = '';
  setGoogleLoading(false);
  show('authScreen', true);
};

// ============================================================================
// REAL-TIME SFU MEETING ROOM & COLLABORATION
// ============================================================================
const mtg = {
  ws: null,
  pc: null,
  meetingKey: '',
  passcode: '',
  displayName: '',
  selfPeerId: '',
  role: 'participant',
  meetingMeta: null,
  participants: new Map(), // peer_id -> participant object
  waitingRoom: [],
  remoteStreams: new Map(), // stream_id -> MediaStream
  streamToPeer: new Map(), // stream_id -> { peer_id, source }
  micTrack: null,
  camTrack: null,
  screenTrack: null,
  audioSender: null,
  camSender: null,
  screenSender: null,
  videoMids: [],
  micOn: true,
  camOn: true,
  screenOn: false,
  handRaised: false,
  viewMode: 'gallery', // gallery | speaker
  activeSpeakerId: '',
  facingMode: 'user',
  startedAt: 0,
  timerInterval: null,
  statsInterval: null,
  speakerInterval: null,
  audioCtx: null,
  analysers: new Map(),
  makingOffer: false,
  ignoreOffer: false,
  recorder: null,
  recChunks: [],
  recStartMs: 0,
  recCanvasRaf: null,
  recMixCtx: null,
  intentionalLeave: false,
  pendingShareScreen: false,
  nativeScreenCanvas: null,
  sigQueue: Promise.resolve(),
};
window.__duetMtg = mtg;

async function joinDuetMeeting(meetingKey, passcode, displayName, shareImmediately = false) {
  mtg.meetingKey = meetingKey;
  mtg.passcode = passcode;
  mtg.displayName = displayName || state.user?.display_name || 'Guest';
  mtg.intentionalLeave = false;
  mtg.pendingShareScreen = shareImmediately;
  mtg.participants.clear();
  mtg.waitingRoom = [];
  mtg.remoteStreams.clear();
  mtg.streamToPeer.clear();

  if (window.Mobile?.startCallService) {
    try { window.Mobile.startCallService(meetingKey); } catch {}
  }

  show('meetingRoom', true);
  show('waitingOverlay', false);
  show('recConsentBanner', false);
  $('mtgGrid').replaceChildren();
  $('mtgChatMessages').replaceChildren();
  $('mtgNetStats').textContent = 'Connecting SFU…';

  await acquireInitialLocalMedia();
  connectMeetingWs();
}

async function acquireInitialLocalMedia() {
  const camConstraints = state.settings.cam_id
    ? { deviceId: { exact: state.settings.cam_id }, width: { ideal: state.settings.hd_video ? 1280 : 640 }, height: { ideal: state.settings.hd_video ? 720 : 360 } }
    : { facingMode: mtg.facingMode, width: { ideal: state.settings.hd_video ? 1280 : 640 }, height: { ideal: state.settings.hd_video ? 720 : 360 } };
  const micConstraints = {
    deviceId: state.settings.mic_id ? { exact: state.settings.mic_id } : undefined,
    echoCancellation: !!state.settings.echo_cancellation,
    noiseSuppression: !!state.settings.noise_suppression,
  };
  try {
    const stream = await navigator.mediaDevices.getUserMedia({ audio: micConstraints, video: camConstraints });
    mtg.micTrack = stream.getAudioTracks()[0] || null;
    mtg.camTrack = stream.getVideoTracks()[0] || null;
    mtg.micOn = !!mtg.micTrack;
    mtg.camOn = !!mtg.camTrack;
  } catch {
    // Try audio-only if camera unavailable
    try {
      const s2 = await navigator.mediaDevices.getUserMedia({ audio: micConstraints });
      mtg.micTrack = s2.getAudioTracks()[0] || null;
      mtg.micOn = !!mtg.micTrack;
      mtg.camOn = false;
    } catch {
      mtg.micOn = false;
      mtg.camOn = false;
    }
  }
  updateDockControlsUI();
}

function connectMeetingWs() {
  if (mtg.ws) {
    try { mtg.ws.close(); } catch {}
  }
  const url = state.serverUrl.replace(/^http/, 'ws') + '/ws/meeting?token=' + encodeURIComponent(state.token);
  const ws = new WebSocket(url);
  mtg.ws = ws;

  ws.onopen = () => {
    ws.send(JSON.stringify({
      type: 'join_meeting',
      meeting_key: mtg.meetingKey,
      passcode: mtg.passcode,
      name: mtg.displayName,
      peer_id: mtg.selfPeerId || undefined,
    }));
  };

  ws.onclose = () => {
    if (!mtg.intentionalLeave && !$('meetingRoom').hidden) {
      $('mtgNetStats').textContent = 'Connection lost — Reconnecting…';
      setTimeout(() => {
        if (!mtg.intentionalLeave && !$('meetingRoom').hidden) connectMeetingWs();
      }, 2000);
    }
  };

  ws.onmessage = async (e) => {
    let msg;
    try { msg = JSON.parse(e.data); } catch { return; }

    switch (msg.type) {
      case 'waiting_room':
        mtg.selfPeerId = msg.peer_id;
        $('waitTitle').textContent = `Waiting for ${msg.host_name} to admit you…`;
        $('waitMeta').textContent = `${msg.title} · ID: ${msg.meeting_code}`;
        show('waitingOverlay', true);
        break;
      case 'waiting_denied':
        toast(msg.reason || 'Host declined your request to join');
        await leaveMeetingLocal();
        break;
      case 'admitted':
        show('waitingOverlay', false);
        ws.send(JSON.stringify({ type: 'admitted_ack' }));
        break;
      case 'joined_meeting':
        show('waitingOverlay', false);
        await onJoinedMeeting(msg);
        break;
      case 'participant_joined':
        mtg.participants.set(msg.participant.peer_id, msg.participant);
        renderMeetingGrid();
        renderParticipantList();
        break;
      case 'participant_updated':
        mtg.participants.set(msg.participant.peer_id, msg.participant);
        if (msg.participant.peer_id === mtg.selfPeerId) {
          mtg.role = msg.participant.role;
          updateRolePermissionsUI();
        }
        renderMeetingGrid();
        renderParticipantList();
        break;
      case 'participant_left':
        mtg.participants.delete(msg.peer_id);
        for (const [sid, info] of mtg.streamToPeer.entries()) {
          if (info.peer_id === msg.peer_id) {
            mtg.streamToPeer.delete(sid);
            mtg.remoteStreams.delete(sid);
          }
        }
        renderMeetingGrid();
        renderParticipantList();
        break;
      case 'waiting_list_updated':
        mtg.waitingRoom = msg.waiting_room || [];
        renderWaitingQueue();
        break;
      case 'track_map':
        mtg.streamToPeer.set(msg.stream_id, { peer_id: msg.peer_id, source: msg.source });
        renderMeetingGrid();
        break;
      case 'rtc_offer':
        mtg.sigQueue = mtg.sigQueue.then(() => handleServerRtcOffer(msg.sdp)).catch((err) => console.warn('Offer err:', err));
        break;
      case 'rtc_answer':
        mtg.sigQueue = mtg.sigQueue.then(async () => {
          if (mtg.pc && mtg.pc.signalingState === 'have-local-offer') {
            await mtg.pc.setRemoteDescription({ type: 'answer', sdp: msg.sdp });
          }
        }).catch((err) => console.warn('Answer err:', err));
        break;
      case 'ice_candidate':
        mtg.sigQueue = mtg.sigQueue.then(async () => {
          if (mtg.pc && msg.candidate && mtg.pc.remoteDescription) {
            try { await mtg.pc.addIceCandidate(msg.candidate); } catch {}
          }
        });
        break;
      case 'rtc_state':
        $('mtgNetStats').textContent = `SFU: ${msg.state}`;
        break;
      case 'force_mute':
        if (mtg.micTrack) {
          mtg.micTrack.enabled = false;
          mtg.micOn = false;
          updateDockControlsUI();
          syncMediaState();
          toast(`${msg.by_name} muted your microphone`);
        }
        break;
      case 'force_video_off':
        if (mtg.camTrack) {
          mtg.camTrack.enabled = false;
          mtg.camOn = false;
          updateDockControlsUI();
          syncMediaState();
          toast(`${msg.by_name} stopped your camera`);
        }
        break;
      case 'kicked':
        toast(msg.reason || 'Removed from meeting');
        await leaveMeetingLocal();
        break;
      case 'meeting_ended':
        toast(`Meeting ended by ${msg.by_name}`);
        await leaveMeetingLocal();
        break;
      case 'meeting_settings_updated':
        if (mtg.meetingMeta) Object.assign(mtg.meetingMeta, msg);
        show('mtgLockedBadge', !!msg.is_locked);
        updateHostButtonsLabels();
        break;
      case 'reaction':
        spawnFloatingReaction(msg.name, msg.emoji);
        break;
      case 'meeting_chat':
        appendMeetingChat(msg.message);
        break;
      case 'recording_status':
        onRecordingStatus(msg);
        break;
      case 'error':
        toast(msg.message || 'Meeting error');
        if (!mtg.selfPeerId) await leaveMeetingLocal();
        break;
    }
  };
}

async function onJoinedMeeting(msg) {
  mtg.selfPeerId = msg.self_peer_id;
  mtg.role = msg.role;
  mtg.meetingMeta = msg.meeting;
  mtg.waitingRoom = msg.waiting_room || [];
  mtg.participants.clear();
  for (const p of msg.participants || []) mtg.participants.set(p.peer_id, p);

  $('mtgRoomTitle').textContent = msg.meeting.title;
  $('mtgRoomCode').textContent = msg.meeting.meeting_code;
  show('mtgLockedBadge', !!msg.meeting.is_locked);

  if (msg.meeting.mute_on_entry && mtg.role !== 'host' && mtg.micTrack) {
    mtg.micTrack.enabled = false;
    mtg.micOn = false;
  }

  mtg.startedAt = Date.now();
  clearInterval(mtg.timerInterval);
  mtg.timerInterval = setInterval(() => {
    const sec = Math.floor((Date.now() - mtg.startedAt) / 1000);
    const mm = String(Math.floor(sec / 60)).padStart(2, '0');
    const ss = String(sec % 60).padStart(2, '0');
    $('mtgElapsed').textContent = `${mm}:${ss}`;
  }, 1000);

  $('mtgChatMessages').replaceChildren();
  for (const m of msg.chat_history || []) appendMeetingChat(m);

  updateRolePermissionsUI();
  updateDockControlsUI();
  renderWaitingQueue();
  renderParticipantList();
  renderMeetingGrid();

  if (msg.recording_active) {
    onRecordingStatus({ active: true, by_name: msg.recording_by_name || 'Host', consent_count: 1 });
  }

  await startSfuPeerConnection(msg.ice_servers || []);
  syncMediaState();

  if (mtg.pendingShareScreen) {
    mtg.pendingShareScreen = false;
    toggleScreenShare().catch((err) => toast('Screen share: ' + err.message));
  }
}

async function startSfuPeerConnection(iceServers) {
  if (mtg.pc) { try { mtg.pc.close(); } catch {} }
  mtg.remoteStreams.clear();
  mtg.streamToPeer.clear();
  const pc = (mtg.pc = new RTCPeerConnection({ iceServers }));

  // Pre-allocate 1 audio + 2 video transceivers (slot 0 = camera, slot 1 = screen)
  const audioT = pc.addTransceiver('audio', { direction: 'sendrecv' });
  const camT = pc.addTransceiver('video', { direction: 'sendrecv' });
  const scrT = pc.addTransceiver('video', { direction: 'sendrecv' });
  mtg.audioSender = audioT.sender;
  mtg.camSender = camT.sender;
  mtg.screenSender = scrT.sender;

  if (mtg.micTrack) await mtg.audioSender.replaceTrack(mtg.micTrack);
  if (mtg.camTrack) await mtg.camSender.replaceTrack(mtg.camTrack);
  if (mtg.screenTrack) await mtg.screenSender.replaceTrack(mtg.screenTrack);

  pc.onicecandidate = (e) => {
    if (e.candidate && mtg.ws?.readyState === 1) {
      mtg.ws.send(JSON.stringify({ type: 'ice_candidate', candidate: e.candidate }));
    }
  };

  pc.ontrack = (e) => {
    const stream = e.streams?.[0] || new MediaStream([e.track]);
    const sid = stream.id || e.track.id;
    let existing = mtg.remoteStreams.get(sid);
    if (!existing) {
      existing = new MediaStream();
      mtg.remoteStreams.set(sid, existing);
    }
    if (!existing.getTracks().some((t) => t.id === e.track.id)) {
      existing.addTrack(e.track);
    }
    if (e.track.kind === 'audio') attachSpeakerAnalyser(sid, existing);
    renderMeetingGrid();
  };

  pc.onconnectionstatechange = () => {
    if (mtg.pc !== pc) return;
    $('mtgNetStats').textContent = `SFU: ${pc.connectionState}`;
    if (pc.connectionState === 'failed' && !mtg.intentionalLeave) {
      toast('Media connection interrupted — attempting ICE restart…');
      setTimeout(() => {
        if (!mtg.intentionalLeave && mtg.ws?.readyState === 1) {
          startSfuPeerConnection(iceServers).catch(() => {});
        }
      }, 2000);
    }
  };

  mtg.makingOffer = true;
  const offer = await pc.createOffer();
  await pc.setLocalDescription(offer);
  mtg.videoMids = [camT.mid || '1', scrT.mid || '2'];
  mtg.makingOffer = false;

  mtg.ws?.send(JSON.stringify({
    type: 'rtc_offer',
    sdp: pc.localDescription.sdp,
    video_mids: mtg.videoMids,
  }));

  clearInterval(mtg.statsInterval);
  mtg.statsInterval = setInterval(pollRtcStats, 3000);
}

async function handleServerRtcOffer(sdp) {
  const pc = mtg.pc;
  if (!pc) return;
  try {
    const collision = mtg.makingOffer || pc.signalingState !== 'stable';
    if (collision) {
      await Promise.all([
        pc.setLocalDescription({ type: 'rollback' }),
        pc.setRemoteDescription({ type: 'offer', sdp }),
      ]);
    } else {
      await pc.setRemoteDescription({ type: 'offer', sdp });
    }
    const answer = await pc.createAnswer();
    await pc.setLocalDescription(answer);
    mtg.ws?.send(JSON.stringify({ type: 'rtc_answer', sdp: pc.localDescription.sdp }));
  } catch (err) {
    console.warn('Renegotiation warning:', err);
  }
}

async function pollRtcStats() {
  if (!mtg.pc || mtg.pc.connectionState !== 'connected') return;
  try {
    const stats = await mtg.pc.getStats();
    let rttMs = null;
    stats.forEach((rep) => {
      if (rep.type === 'candidate-pair' && rep.state === 'succeeded' && rep.currentRoundTripTime != null) {
        rttMs = Math.round(rep.currentRoundTripTime * 1000);
      }
    });
    if (rttMs !== null) {
      $('mtgNetStats').textContent = `SFU Connected · ${rttMs}ms RTT`;
    }
  } catch {}
}

function attachSpeakerAnalyser(key, stream) {
  try {
    if (!mtg.audioCtx) mtg.audioCtx = new (window.AudioContext || window.webkitAudioContext)();
    if (mtg.analysers.has(key)) return;
    const src = mtg.audioCtx.createMediaStreamSource(stream);
    const analyser = mtg.audioCtx.createAnalyser();
    analyser.fftSize = 128;
    src.connect(analyser);
    mtg.analysers.set(key, analyser);
    if (!mtg.speakerInterval) {
      const buf = new Uint8Array(analyser.frequencyBinCount);
      mtg.speakerInterval = setInterval(() => {
        let bestPeer = '';
        let bestLevel = 16;
        for (const [sid, an] of mtg.analysers.entries()) {
          an.getByteFrequencyData(buf);
          const avg = buf.reduce((a, b) => a + b, 0) / buf.length;
          if (avg > bestLevel) {
            bestLevel = avg;
            const info = mtg.streamToPeer.get(sid);
            if (info) bestPeer = info.peer_id;
          }
        }
        if (bestPeer && bestPeer !== mtg.activeSpeakerId) {
          mtg.activeSpeakerId = bestPeer;
          for (const tile of $('mtgGrid').children) {
            tile.classList.toggle('speaking', tile.dataset.peerId === bestPeer);
          }
          if (mtg.viewMode === 'speaker') renderMeetingGrid();
        }
      }, 300);
    }
  } catch {}
}

function renderMeetingGrid() {
  const grid = $('mtgGrid');
  const stage = $('mtgStage');
  stage.className = 'mtg-stage ' + mtg.viewMode;
  grid.replaceChildren();

  // Render any active screen shares first (pinned)
  for (const [sid, stream] of mtg.remoteStreams.entries()) {
    const info = mtg.streamToPeer.get(sid);
    if (info?.source === 'screen' && stream.getVideoTracks().length) {
      const owner = mtg.participants.get(info.peer_id);
      if (owner?.screen_on) {
        const tile = buildVideoTile({
          peerId: info.peer_id,
          name: `${owner.name} (Screen)`,
          stream,
          camOn: true,
          micOn: true,
          isMirror: false,
          isContain: true,
          pinned: true,
          mutedAudio: true,
          color: owner.avatar_color,
        });
        grid.append(tile);
      }
    }
  }
  if (mtg.screenOn && mtg.screenTrack) {
    grid.append(
      buildVideoTile({
        peerId: mtg.selfPeerId,
        name: `${mtg.displayName} (Your Screen)`,
        stream: new MediaStream([mtg.screenTrack]),
        camOn: true,
        micOn: mtg.micOn,
        isMirror: false,
        isContain: true,
        pinned: true,
        mutedAudio: true,
        color: '#81efcc',
      })
    );
  }

  // Participant tiles
  const participants = Array.from(mtg.participants.values());
  if (mtg.viewMode === 'speaker' && participants.length > 1) {
    const focus =
      participants.find((p) => p.peer_id === mtg.activeSpeakerId) ||
      participants.find((p) => p.peer_id !== mtg.selfPeerId) ||
      participants[0];
    participants.sort((a, b) => (a.peer_id === focus.peer_id ? -1 : b.peer_id === focus.peer_id ? 1 : 0));
  }

  for (const p of participants) {
    const isSelf = p.peer_id === mtg.selfPeerId;
    let stream = null;
    if (isSelf) {
      if (mtg.camTrack && mtg.camOn) stream = new MediaStream([mtg.camTrack]);
    } else {
      for (const [sid, info] of mtg.streamToPeer.entries()) {
        if (info.peer_id === p.peer_id && info.source !== 'screen') {
          stream = mtg.remoteStreams.get(sid);
          break;
        }
      }
      // Fallback: also bind by stream id convention `duet-{peer_id}`
      if (!stream) stream = mtg.remoteStreams.get('duet-' + p.peer_id) || null;
    }

    const tile = buildVideoTile({
      peerId: p.peer_id,
      name: isSelf ? `${p.name} (You)` : p.name,
      stream,
      camOn: p.cam_on,
      micOn: p.mic_on,
      handRaised: p.hand_raised,
      role: p.role,
      isMirror: isSelf && state.settings.mirror_self && mtg.facingMode === 'user',
      isContain: false,
      pinned: false,
      mutedAudio: isSelf,
      color: p.avatar_color,
    });
    if (p.peer_id === mtg.activeSpeakerId) tile.classList.add('speaking');
    grid.append(tile);
  }
}

function buildVideoTile({ peerId, name, stream, camOn, micOn, handRaised, role, isMirror, isContain, pinned, mutedAudio, color }) {
  const tile = document.createElement('div');
  tile.className = 'video-tile' + (pinned ? ' pinned' : '');
  tile.dataset.peerId = peerId;

  const av = document.createElement('div');
  av.className = 'tile-avatar';
  av.textContent = (name || 'D')[0].toUpperCase();
  if (color) av.style.background = color;
  tile.append(av);

  if (stream && (stream.getVideoTracks().length || stream.getAudioTracks().length)) {
    const vid = document.createElement('video');
    vid.autoplay = true;
    vid.playsInline = true;
    vid.muted = !!mutedAudio;
    vid.srcObject = stream;
    if (isMirror) vid.classList.add('mirror');
    if (isContain) vid.classList.add('contain');
    if (!camOn || !stream.getVideoTracks().length) {
      vid.style.opacity = '0';
    } else {
      av.style.display = 'none';
    }
    if (!mutedAudio && state.settings.speaker_id && vid.setSinkId) {
      vid.setSinkId(state.settings.speaker_id).catch(() => {});
    }
    tile.append(vid);
    vid.play().catch(() => {});
  }

  const ov = document.createElement('div');
  ov.className = 'tile-overlay';
  const roleTag = role === 'host' ? ' · Host' : role === 'cohost' ? ' · Co-host' : '';
  ov.innerHTML = `
    <div class="tile-name">${escapeHtml(name)}${roleTag}</div>
    <div class="tile-badges">
      ${handRaised ? '<span class="tile-pill">✋</span>' : ''}
      ${micOn ? '' : '<span class="tile-pill">🔇</span>'}
    </div>`;
  tile.append(ov);
  return tile;
}

// ============================================================================
// IN-MEETING CONTROLS (Mic, Cam, Switch Cam, Screen Share, View, Audio Route, Recording)
// ============================================================================
function syncMediaState() {
  if (mtg.ws?.readyState === 1) {
    mtg.ws.send(JSON.stringify({
      type: 'media_state',
      mic_on: mtg.micOn,
      cam_on: mtg.camOn,
      screen_on: mtg.screenOn,
    }));
  }
}

function updateDockControlsUI() {
  $('ctlMicBtn').classList.toggle('active', mtg.micOn);
  $('ctlMicBtn').querySelector('small').textContent = mtg.micOn ? 'Mute' : 'Unmute';
  $('ctlCamBtn').classList.toggle('active', mtg.camOn);
  $('ctlCamBtn').querySelector('small').textContent = mtg.camOn ? 'Stop Video' : 'Start Video';
  $('ctlShareBtn').classList.toggle('active', mtg.screenOn);
  $('ctlShareBtn').querySelector('small').textContent = mtg.screenOn ? 'Stop Share' : 'Share';
  $('ctlHandBtn').classList.toggle('warn', mtg.handRaised);
  $('ctlHandBtn').querySelector('small').textContent = mtg.handRaised ? 'Lower Hand' : 'Raise Hand';
}

function updateRolePermissionsUI() {
  const priv = mtg.role === 'host' || mtg.role === 'cohost';
  show('hostControlsBar', priv);
  show('ctlEndAllBtn', mtg.role === 'host');
  show('ctlRecordBtn', priv && mtg.meetingMeta?.allow_recording !== false);
  updateHostButtonsLabels();
}

function updateHostButtonsLabels() {
  if (!mtg.meetingMeta) return;
  $('hcLockBtn').textContent = mtg.meetingMeta.is_locked ? 'Unlock' : 'Lock';
  $('hcWaitBtn').textContent = mtg.meetingMeta.waiting_room ? 'Waiting: ON' : 'Waiting: OFF';
  $('hcSharePolicyBtn').textContent = mtg.meetingMeta.host_only_share ? 'Host Share Only' : 'All Can Share';
}

$('ctlMicBtn').onclick = async () => {
  if (!mtg.micTrack) {
    try {
      const s = await navigator.mediaDevices.getUserMedia({ audio: true });
      mtg.micTrack = s.getAudioTracks()[0];
      if (mtg.audioSender) await mtg.audioSender.replaceTrack(mtg.micTrack);
      mtg.micOn = true;
    } catch (e) {
      return toast('Mic permission denied');
    }
  } else {
    mtg.micOn = !mtg.micOn;
    mtg.micTrack.enabled = mtg.micOn;
  }
  updateDockControlsUI();
  syncMediaState();
  renderMeetingGrid();
};

$('ctlCamBtn').onclick = async () => {
  if (!mtg.camTrack) {
    try {
      const s = await navigator.mediaDevices.getUserMedia({ video: { facingMode: mtg.facingMode, width: { ideal: 1280 }, height: { ideal: 720 } } });
      mtg.camTrack = s.getVideoTracks()[0];
      if (mtg.camSender) await mtg.camSender.replaceTrack(mtg.camTrack);
      mtg.camOn = true;
    } catch (e) {
      return toast('Camera permission denied');
    }
  } else {
    mtg.camOn = !mtg.camOn;
    mtg.camTrack.enabled = mtg.camOn;
  }
  updateDockControlsUI();
  syncMediaState();
  renderMeetingGrid();
};

$('ctlSwitchCamBtn').onclick = async () => {
  mtg.facingMode = mtg.facingMode === 'user' ? 'environment' : 'user';
  try {
    const s = await navigator.mediaDevices.getUserMedia({
      video: { facingMode: mtg.facingMode, width: { ideal: state.settings.hd_video ? 1280 : 640 }, height: { ideal: state.settings.hd_video ? 720 : 360 } },
    });
    const nextTrack = s.getVideoTracks()[0];
    if (mtg.camSender) await mtg.camSender.replaceTrack(nextTrack);
    if (mtg.camTrack) mtg.camTrack.stop();
    mtg.camTrack = nextTrack;
    mtg.camOn = true;
    updateDockControlsUI();
    syncMediaState();
    renderMeetingGrid();
    toast(`Switched to ${mtg.facingMode === 'user' ? 'front' : 'rear'} camera`);
  } catch {
    toast('Could not switch camera on this device');
  }
};

// Native Android Screen Frame receiver (MediaProjection -> Canvas -> captureStream)
window.__duetOnNativeScreenFrame = (dataUrl) => {
  if (!mtg.nativeScreenCanvas) return;
  const img = new Image();
  img.onload = () => {
    const ctx = mtg.nativeScreenCanvas.getContext('2d');
    if (mtg.nativeScreenCanvas.width !== img.width || mtg.nativeScreenCanvas.height !== img.height) {
      mtg.nativeScreenCanvas.width = img.width || 720;
      mtg.nativeScreenCanvas.height = img.height || 1280;
    }
    ctx.drawImage(img, 0, 0);
  };
  img.src = dataUrl;
};

async function toggleScreenShare() {
  if (mtg.screenOn) {
    if (window.Mobile?.stopScreenShare) {
      try { window.Mobile.stopScreenShare(); } catch {}
    }
    if (mtg.screenTrack) mtg.screenTrack.stop();
    mtg.screenTrack = null;
    if (mtg.screenSender) await mtg.screenSender.replaceTrack(null);
    mtg.screenOn = false;
    updateDockControlsUI();
    syncMediaState();
    renderMeetingGrid();
    return;
  }
  if (mtg.meetingMeta?.host_only_share && mtg.role === 'participant') {
    return toast('Host restricted screen sharing');
  }
  if (window.Mobile?.startScreenShare) {
    mtg.nativeScreenCanvas = document.createElement('canvas');
    mtg.nativeScreenCanvas.width = 720;
    mtg.nativeScreenCanvas.height = 1280;
    const ctx = mtg.nativeScreenCanvas.getContext('2d');
    ctx.fillStyle = '#0b1014';
    ctx.fillRect(0, 0, 720, 1280);
    window.Mobile.startScreenShare();
    const stream = mtg.nativeScreenCanvas.captureStream(15);
    mtg.screenTrack = stream.getVideoTracks()[0];
  } else {
    const stream = await navigator.mediaDevices.getDisplayMedia({ video: { frameRate: 15 }, audio: false });
    mtg.screenTrack = stream.getVideoTracks()[0];
  }
  mtg.screenTrack.onended = () => {
    if (mtg.screenOn) toggleScreenShare().catch(() => {});
  };
  if (mtg.screenSender) await mtg.screenSender.replaceTrack(mtg.screenTrack);
  mtg.screenOn = true;
  updateDockControlsUI();
  syncMediaState();
  renderMeetingGrid();
}
$('ctlShareBtn').onclick = () => toggleScreenShare().catch((e) => toast(e.message));

$('mtgViewModeBtn').onclick = () => {
  mtg.viewMode = mtg.viewMode === 'gallery' ? 'speaker' : 'gallery';
  $('mtgViewModeBtn').textContent = mtg.viewMode === 'gallery' ? '⊞ Gallery' : '▣ Speaker';
  renderMeetingGrid();
};

$('mtgFullscreenBtn').onclick = () => {
  if (!document.fullscreenElement) {
    $('meetingRoom').requestFullscreen?.().catch(() => {});
  } else {
    document.exitFullscreen?.().catch(() => {});
  }
};

$('mtgAudioRouteBtn').onchange = () => {
  const route = $('mtgAudioRouteBtn').value;
  if (window.Mobile?.setAudioRoute) {
    window.Mobile.setAudioRoute(route);
    toast('Audio routed to ' + route);
  } else {
    toast('Audio output: ' + route);
  }
};

$('mtgCopyInviteBtn').onclick = async () => {
  const link = `${state.serverUrl}/?join=${encodeURIComponent(mtg.meetingMeta?.meeting_code || mtg.meetingKey)}`;
  try { await navigator.clipboard.writeText(link); toast('Meeting invite copied!'); } catch { toast(link); }
};

// ============================================================================
// PARTICIPANTS, WAITING ROOM, HOST CONTROLS, CHAT, REACTIONS, RECORDING
// ============================================================================
function openDrawer(tab) {
  show('mtgDrawer', true);
  show('drawerPartsPane', tab === 'parts');
  show('drawerChatPane', tab === 'chat');
  $('drawerTabParts').classList.toggle('active', tab === 'parts');
  $('drawerTabChat').classList.toggle('active', tab === 'chat');
  if (tab === 'chat') {
    $('ctlChatDot').hidden = true;
    $('ctlChatDot').textContent = '0';
  }
}
$('ctlPartsBtn').onclick = () => ($('mtgDrawer').hidden || $('drawerPartsPane').hidden ? openDrawer('parts') : show('mtgDrawer', false));
$('ctlChatBtn').onclick = () => ($('mtgDrawer').hidden || $('drawerChatPane').hidden ? openDrawer('chat') : show('mtgDrawer', false));
$('drawerTabParts').onclick = () => openDrawer('parts');
$('drawerTabChat').onclick = () => openDrawer('chat');
$('drawerCloseBtn').onclick = () => show('mtgDrawer', false);

function renderWaitingQueue() {
  const priv = mtg.role === 'host' || mtg.role === 'cohost';
  const count = mtg.waitingRoom.length;
  show('waitingQueueSection', priv && count > 0);
  $('waitQueueCount').textContent = count;
  $('ctlWaitDot').textContent = count;
  $('ctlWaitDot').hidden = !(priv && count > 0);

  const box = $('waitingQueueList');
  box.replaceChildren();
  for (const w of mtg.waitingRoom) {
    const row = document.createElement('div');
    row.className = 'list-row';
    row.innerHTML = `
      <div class="list-row-main"><div class="list-row-title">${escapeHtml(w.name)}</div></div>
      <div class="row-actions">
        <button class="btn primary xs" data-admit>Admit</button>
        <button class="btn danger xs" data-deny>Deny</button>
      </div>`;
    row.querySelector('[data-admit]').onclick = () => sendHostAction('admit', w.peer_id);
    row.querySelector('[data-deny]').onclick = () => sendHostAction('deny', w.peer_id);
    box.append(row);
  }
}

function renderParticipantList() {
  const list = Array.from(mtg.participants.values()).sort((a, b) => {
    if (a.hand_raised !== b.hand_raised) return a.hand_raised ? -1 : 1;
    if (a.role === 'host') return -1;
    return a.name.localeCompare(b.name);
  });
  $('drawerPartCount').textContent = list.length;

  // Update DM target dropdown
  const dmSel = $('mtgChatTarget');
  const prev = dmSel.value;
  dmSel.replaceChildren();
  const allOpt = document.createElement('option');
  allOpt.value = '';
  allOpt.textContent = 'Everyone';
  dmSel.append(allOpt);
  for (const p of list) {
    if (p.peer_id !== mtg.selfPeerId) {
      const o = document.createElement('option');
      o.value = p.peer_id;
      o.textContent = p.name;
      dmSel.append(o);
    }
  }
  dmSel.value = prev;

  const box = $('participantList');
  box.replaceChildren();
  const priv = mtg.role === 'host' || mtg.role === 'cohost';

  for (const p of list) {
    const isSelf = p.peer_id === mtg.selfPeerId;
    const row = document.createElement('div');
    row.className = 'list-row';
    const badges = `${p.hand_raised ? '✋ ' : ''}${p.mic_on ? '🎙' : '🔇'} ${p.cam_on ? '📷' : '🚫'}`;
    let hostBtns = '';
    if (priv && !isSelf && p.role !== 'host') {
      hostBtns = `
        <div class="row-actions mt-8">
          <button class="btn xs" data-act="mute">Mute</button>
          <button class="btn xs" data-act="disable_video">Stop Cam</button>
          ${mtg.role === 'host' ? `<button class="btn xs" data-act="${p.role === 'cohost' ? 'demote_cohost' : 'promote_cohost'}">${p.role === 'cohost' ? 'Demote' : 'Co-host'}</button>` : ''}
          <button class="btn danger xs" data-act="kick">Remove</button>
        </div>`;
    }
    row.innerHTML = `
      <div class="list-row-main">
        <div class="list-row-title">${escapeHtml(p.name)} ${isSelf ? '(You)' : ''} <span class="muted">${p.role !== 'participant' ? '· ' + p.role : ''}</span></div>
        <div class="list-row-sub">${badges}</div>
        ${hostBtns}
      </div>`;
    for (const b of row.querySelectorAll('[data-act]')) {
      b.onclick = () => sendHostAction(b.dataset.act, p.peer_id);
    }
    box.append(row);
  }
}

function sendHostAction(action, targetPeerId) {
  mtg.ws?.send(JSON.stringify({ type: 'host_action', action, target_peer_id: targetPeerId }));
}

$('admitAllBtn').onclick = () => sendHostAction('admit_all');
$('hcMuteAllBtn').onclick = () => sendHostAction('mute_all');
$('hcLockBtn').onclick = () => sendHostAction(mtg.meetingMeta?.is_locked ? 'unlock' : 'lock');
$('hcWaitBtn').onclick = () => sendHostAction(mtg.meetingMeta?.waiting_room ? 'waiting_room_off' : 'waiting_room_on');
$('hcSharePolicyBtn').onclick = () => sendHostAction(mtg.meetingMeta?.host_only_share ? 'host_only_share_off' : 'host_only_share_on');

$('ctlHandBtn').onclick = () => {
  mtg.handRaised = !mtg.handRaised;
  updateDockControlsUI();
  mtg.ws?.send(JSON.stringify({ type: 'raise_hand', raised: mtg.handRaised }));
};

$('ctlReactBtn').onclick = () => show('reactPicker', $('reactPicker').hidden);
for (const b of $('reactPicker').querySelectorAll('button')) {
  b.onclick = () => {
    mtg.ws?.send(JSON.stringify({ type: 'reaction', emoji: b.dataset.emoji }));
    show('reactPicker', false);
  };
}

function spawnFloatingReaction(who, emoji) {
  const layer = $('reactionFloatLayer');
  const el = document.createElement('div');
  el.className = 'float-emoji';
  el.style.left = 15 + Math.random() * 70 + '%';
  el.textContent = emoji;
  el.title = who;
  layer.append(el);
  setTimeout(() => el.remove(), 2700);
}

// In-meeting Chat + File Share
function appendMeetingChat(m) {
  const box = $('mtgChatMessages');
  const mine = m.sender_id === mtg.selfPeerId;
  const div = document.createElement('div');
  div.className = 'chat-bubble' + (mine ? ' mine' : '');
  const dmLabel = m.to_peer_id ? ' (Direct Message)' : '';
  const fileHtml = m.file_id
    ? `<div class="mt-8"><a class="btn xs" href="${state.serverUrl}/api/files/${encodeURIComponent(m.file_id)}" target="_blank" rel="noopener">📎 ${escapeHtml(m.file_name || 'File')}</a></div>`
    : '';
  div.innerHTML = `<div class="meta">${escapeHtml(m.sender_name)}${dmLabel}</div><div>${escapeHtml(m.body)}</div>${fileHtml}`;
  box.append(div);
  box.scrollTop = box.scrollHeight;

  if ($('mtgDrawer').hidden || $('drawerChatPane').hidden) {
    const dot = $('ctlChatDot');
    dot.textContent = (Number(dot.textContent) || 0) + 1;
    dot.hidden = false;
  }
}

$('mtgChatForm').onsubmit = (e) => {
  e.preventDefault();
  const body = $('mtgChatInput').value.trim();
  if (!body || mtg.ws?.readyState !== 1) return;
  const to = $('mtgChatTarget').value || null;
  mtg.ws.send(JSON.stringify({ type: 'meeting_chat', body, to_peer_id: to }));
  $('mtgChatInput').value = '';
};

$('mtgChatAttachBtn').onclick = () => $('mtgChatFile').click();
$('mtgChatFile').onchange = async () => {
  const file = $('mtgChatFile').files?.[0];
  if (!file) return;
  try {
    const fd = new FormData();
    fd.append('file', file);
    const res = await api('/api/files/upload', { method: 'POST', body: fd });
    mtg.ws?.send(JSON.stringify({
      type: 'meeting_chat',
      body: `Shared file: ${res.file.original_name}`,
      to_peer_id: $('mtgChatTarget').value || null,
      file_id: res.file.id,
      file_name: res.file.original_name,
      file_size: res.file.size_bytes,
    }));
  } catch (err) {
    toast(err.message);
  } finally {
    $('mtgChatFile').value = '';
  }
};

// Consent-gated Recording
function onRecordingStatus(msg) {
  show('mtgRecBadge', !!msg.active);
  $('ctlRecordBtn').classList.toggle('danger', !!msg.active);
  $('ctlRecordBtn').querySelector('small').textContent = msg.active ? 'Stop Rec' : 'Record';
  if (msg.active) {
    $('recConsentText').textContent = `${msg.by_name || 'Host'} started recording (${msg.consent_count || 1} consented). Stay to consent or leave.`;
    show('recConsentBanner', msg.by_peer_id !== mtg.selfPeerId);
  } else {
    show('recConsentBanner', false);
  }
}
$('recConsentOkBtn').onclick = () => {
  mtg.ws?.send(JSON.stringify({ type: 'recording_consent', consented: true }));
  show('recConsentBanner', false);
};
$('recConsentLeaveBtn').onclick = () => $('ctlLeaveBtn').click();

$('ctlRecordBtn').onclick = async () => {
  if (mtg.recorder && mtg.recorder.state === 'recording') {
    mtg.recorder.stop();
    mtg.ws?.send(JSON.stringify({ type: 'recording_state', active: false }));
    return;
  }
  try {
    const canvas = document.createElement('canvas');
    canvas.width = 960;
    canvas.height = 540;
    const ctx = canvas.getContext('2d');
    const drawLoop = () => {
      if (!mtg.recorder || mtg.recorder.state !== 'recording') return;
      ctx.fillStyle = '#0b1014';
      ctx.fillRect(0, 0, canvas.width, canvas.height);
      const vids = Array.from($('mtgGrid').querySelectorAll('video')).filter((v) => v.readyState >= 2 && v.style.opacity !== '0');
      if (vids.length) {
        const cols = vids.length === 1 ? 1 : 2;
        const rows = Math.ceil(vids.length / cols);
        const w = canvas.width / cols;
        const h = canvas.height / rows;
        vids.forEach((v, idx) => {
          const x = (idx % cols) * w;
          const y = Math.floor(idx / cols) * h;
          ctx.drawImage(v, x, y, w, h);
        });
      } else {
        ctx.fillStyle = '#81efcc';
        ctx.font = 'bold 28px sans-serif';
        ctx.fillText(mtg.meetingMeta?.title || 'DUET Recording', 40, 270);
      }
      mtg.recCanvasRaf = requestAnimationFrame(drawLoop);
    };

    const recStream = canvas.captureStream(15);
    const mixCtx = new (window.AudioContext || window.webkitAudioContext)();
    mtg.recMixCtx = mixCtx;
    const dest = mixCtx.createMediaStreamDestination();
    if (mtg.micTrack) mixCtx.createMediaStreamSource(new MediaStream([mtg.micTrack])).connect(dest);
    for (const s of mtg.remoteStreams.values()) {
      if (s.getAudioTracks().length) mixCtx.createMediaStreamSource(s).connect(dest);
    }
    dest.stream.getAudioTracks().forEach((t) => recStream.addTrack(t));

    mtg.recChunks = [];
    mtg.recStartMs = Date.now();
    const rec = new MediaRecorder(recStream, { mimeType: MediaRecorder.isTypeSupported('video/webm;codecs=vp8,opus') ? 'video/webm;codecs=vp8,opus' : 'video/webm' });
    mtg.recorder = rec;
    rec.ondataavailable = (ev) => { if (ev.data.size > 0) mtg.recChunks.push(ev.data); };
    rec.onstop = async () => {
      cancelAnimationFrame(mtg.recCanvasRaf);
      if (mtg.recMixCtx) { try { await mtg.recMixCtx.close(); } catch {} mtg.recMixCtx = null; }
      const blob = new Blob(mtg.recChunks, { type: 'video/webm' });
      const dur = Math.max(1, Math.round((Date.now() - mtg.recStartMs) / 1000));
      if (blob.size > 0) {
        const fd = new FormData();
        fd.append('meeting_id', mtg.meetingMeta?.id || '');
        fd.append('meeting_title', mtg.meetingMeta?.title || 'DUET Meeting');
        fd.append('duration_sec', String(dur));
        fd.append('consent_count', String(mtg.participants.size));
        fd.append('recording', blob, 'recording.webm');
        try {
          await api('/api/recordings/upload', { method: 'POST', body: fd });
          toast('Recording saved to Recordings tab!');
        } catch (err) {
          toast('Upload failed: ' + err.message);
        }
      }
      mtg.recorder = null;
    };
    rec.start(1000);
    drawLoop();
    mtg.ws?.send(JSON.stringify({ type: 'recording_state', active: true }));
    toast('Recording started (participants notified)');
  } catch (err) {
    toast('Recording unavailable: ' + err.message);
  }
};

async function leaveMeetingLocal() {
  mtg.intentionalLeave = true;
  clearInterval(mtg.timerInterval);
  clearInterval(mtg.statsInterval);
  clearInterval(mtg.speakerInterval);
  mtg.speakerInterval = null;
  mtg.analysers.clear();
  if (mtg.recorder && mtg.recorder.state === 'recording') {
    mtg.recorder.stop();
  }
  if (window.Mobile?.stopScreenShare) { try { window.Mobile.stopScreenShare(); } catch {} }
  if (window.Mobile?.stopCallService) { try { window.Mobile.stopCallService(); } catch {} }
  if (mtg.ws) {
    try { mtg.ws.send(JSON.stringify({ type: 'leave_meeting' })); mtg.ws.close(); } catch {}
    mtg.ws = null;
  }
  if (mtg.pc) { try { mtg.pc.close(); } catch {} mtg.pc = null; }
  for (const t of [mtg.micTrack, mtg.camTrack, mtg.screenTrack]) if (t) t.stop();
  mtg.micTrack = mtg.camTrack = mtg.screenTrack = null;
  mtg.screenOn = false;
  mtg.handRaised = false;
  mtg.selfPeerId = '';
  show('meetingRoom', false);
  show('waitingOverlay', false);
  show('mtgDrawer', false);
  await refreshMeetingsAndHistory();
}

$('ctlLeaveBtn').onclick = () => leaveMeetingLocal();
$('waitLeaveBtn').onclick = () => leaveMeetingLocal();
$('ctlEndAllBtn').onclick = async () => {
  sendHostAction('end_meeting');
  await leaveMeetingLocal();
};

function escapeHtml(s) {
  return String(s || '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
}

// ============================================================================
// BOOTSTRAP
// ============================================================================
async function bootstrapWorkspace() {
  updateProfileUI();
  connectGlobalWs();
  await Promise.all([refreshMeetingsAndHistory(), loadContacts(), loadChannelsAndMessages()]);
  const params = new URLSearchParams(location.search);
  const joinParam = params.get('join');
  if (joinParam) {
    history.replaceState({}, '', location.pathname);
    joinDuetMeeting(joinParam, '', state.user?.display_name || 'Guest', false);
  }
}

window.addEventListener('DOMContentLoaded', async () => {
  startClock();
  $('authServerUrl').value = state.serverUrl;
  if (state.token) {
    try {
      const prof = await api('/api/profile');
      state.user = prof;
      localStorage.setItem('duet_user', JSON.stringify(prof));
      show('authScreen', false);
      await bootstrapWorkspace();
      return;
    } catch {
      state.token = '';
      localStorage.removeItem('duet_token');
    }
  }
  show('authScreen', true);
});
