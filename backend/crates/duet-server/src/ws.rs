use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Query, State,
    },
    http::StatusCode,
    response::IntoResponse,
};
use dashmap::DashMap;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio::sync::{mpsc, RwLock};
use uuid::Uuid;
use webrtc::ice_transport::ice_candidate::RTCIceCandidateInit;

use crate::auth::{verify_password, verify_token, Claims};
use crate::sfu::{RoomSfu, SfuEngine, SfuPeerHandle};
use crate::AppState;

#[derive(Debug, Clone, Serialize)]
pub struct ParticipantInfo {
    pub peer_id: String,
    pub user_id: String,
    pub name: String,
    pub avatar_color: String,
    pub role: String, // "host" | "cohost" | "participant"
    pub mic_on: bool,
    pub cam_on: bool,
    pub screen_on: bool,
    pub hand_raised: bool,
    pub connected: bool,
}

#[derive(Debug, Clone)]
pub struct ParticipantEntry {
    pub info: ParticipantInfo,
    pub ws_tx: mpsc::UnboundedSender<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WaitingEntryInfo {
    pub peer_id: String,
    pub user_id: String,
    pub name: String,
    pub avatar_color: String,
    pub requested_at: String,
}

#[derive(Debug, Clone)]
pub struct WaitingEntry {
    pub info: WaitingEntryInfo,
    pub ws_tx: mpsc::UnboundedSender<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MeetingChatMsg {
    pub id: String,
    pub sender_id: String,
    pub sender_name: String,
    pub to_peer_id: Option<String>,
    pub body: String,
    pub file_id: Option<String>,
    pub file_name: Option<String>,
    pub file_size: Option<i64>,
    pub timestamp: String,
}

pub struct MeetingRoomState {
    pub meeting_id: String,
    pub meeting_code: String,
    pub title: String,
    pub host_id: String,
    pub host_name: String,
    pub waiting_room_enabled: bool,
    pub mute_on_entry: bool,
    pub host_only_share: bool,
    pub allow_recording: bool,
    pub is_locked: bool,
    pub recording_active: bool,
    pub recording_by_peer_id: Option<String>,
    pub recording_by_name: Option<String>,
    pub recording_consents: HashSet<String>,
    pub participants: HashMap<String, ParticipantEntry>,
    pub waiting_room: HashMap<String, WaitingEntry>,
    pub admitted_peers: HashMap<String, String>,
    pub kicked_peers: HashSet<String>,
    pub chat: Vec<MeetingChatMsg>,
}

pub struct SignalingHub {
    pub rooms: DashMap<String, Arc<RwLock<MeetingRoomState>>>,
    pub global_users: DashMap<String, Vec<mpsc::UnboundedSender<String>>>,
}

impl SignalingHub {
    pub fn new() -> Self {
        Self {
            rooms: DashMap::new(),
            global_users: DashMap::new(),
        }
    }

    pub fn push_to_user(&self, user_id: &str, payload: &str) {
        if let Some(mut list) = self.global_users.get_mut(user_id) {
            list.retain(|tx| tx.send(payload.to_string()).is_ok());
        }
    }

    pub fn broadcast_global(&self, payload: &str) {
        for mut entry in self.global_users.iter_mut() {
            entry.value_mut().retain(|tx| tx.send(payload.to_string()).is_ok());
        }
    }
}

#[derive(Deserialize)]
pub struct WsQuery {
    pub token: Option<String>,
}

pub async fn ws_global_handler(
    ws: WebSocketUpgrade,
    Query(q): Query<WsQuery>,
    State(state): State<AppState>,
) -> impl IntoResponse {
    let Some(token) = q.token else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Some(claims) = verify_token(&state.config.jwt_secret, &token) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    ws.on_upgrade(move |socket| handle_global_ws(socket, claims, state))
}

async fn handle_global_ws(socket: WebSocket, claims: Claims, state: AppState) {
    let (mut ws_sender, mut ws_receiver) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();

    state
        .hub
        .global_users
        .entry(claims.sub.clone())
        .or_default()
        .push(tx.clone());

    let _ = state.db.update_user_profile(&claims.sub, None, Some("available"), None, None);
    state.hub.broadcast_global(
        &serde_json::json!({
            "type": "presence_update",
            "user_id": claims.sub,
            "status": "available",
        })
        .to_string(),
    );

    let write_task = tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            if ws_sender.send(Message::Text(msg)).await.is_err() {
                break;
            }
        }
    });

    while let Some(Ok(msg)) = ws_receiver.next().await {
        let Message::Text(txt) = msg else {
            continue;
        };
        if !state.check_rate_limit(&format!("ws:{}", claims.sub), 1) {
            let _ = tx.send(
                serde_json::json!({ "type": "error", "message": "Rate limit exceeded" })
                    .to_string(),
            );
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) else {
            continue;
        };
        match v.get("type").and_then(|t| t.as_str()).unwrap_or("") {
            "ping" => {
                let _ = tx.send(
                    serde_json::json!({ "type": "pong", "ts": v.get("ts") }).to_string(),
                );
            }
            "send_chat" => {
                let channel_id = v
                    .get("channel_id")
                    .and_then(|s| s.as_str())
                    .unwrap_or("general")
                    .trim()
                    .to_string();
                let body = v
                    .get("body")
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let file_id = v.get("file_id").and_then(|s| s.as_str()).map(ToOwned::to_owned);
                let file_name = v
                    .get("file_name")
                    .and_then(|s| s.as_str())
                    .map(ToOwned::to_owned);
                let file_size = v.get("file_size").and_then(|n| n.as_i64());

                if body.is_empty() && file_id.is_none() {
                    continue;
                }
                let _ = state.db.ensure_channel(&channel_id, &channel_id, "channel");
                if let Ok(saved) = state.db.insert_chat_message(
                    &Uuid::new_v4().to_string(),
                    &channel_id,
                    &claims.sub,
                    &claims.name,
                    &body,
                    file_id.as_deref(),
                    file_name.as_deref(),
                    file_size,
                ) {
                    state.hub.broadcast_global(
                        &serde_json::json!({
                            "type": "chat_message",
                            "message": saved,
                        })
                        .to_string(),
                    );
                }
            }
            "call_invite" => {
                if let (Some(to_user_id), Some(meeting_code)) = (
                    v.get("to_user_id").and_then(|s| s.as_str()),
                    v.get("meeting_code").and_then(|s| s.as_str()),
                ) {
                    let title = v
                        .get("title")
                        .and_then(|s| s.as_str())
                        .unwrap_or("Instant DUET Call");
                    state.hub.push_to_user(
                        to_user_id,
                        &serde_json::json!({
                            "type": "incoming_call",
                            "from_user_id": claims.sub,
                            "from_name": claims.name,
                            "meeting_code": meeting_code,
                            "title": title,
                        })
                        .to_string(),
                    );
                }
            }
            _ => {}
        }
    }

    write_task.abort();
    if let Some(mut list) = state.hub.global_users.get_mut(&claims.sub) {
        list.retain(|s| !s.same_channel(&tx));
    }
}

pub async fn ws_meeting_handler(
    ws: WebSocketUpgrade,
    Query(q): Query<WsQuery>,
    State(state): State<AppState>,
) -> impl IntoResponse {
    let Some(token) = q.token else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Some(claims) = verify_token(&state.config.jwt_secret, &token) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    ws.on_upgrade(move |socket| handle_meeting_ws(socket, claims, state))
}

async fn handle_meeting_ws(socket: WebSocket, claims: Claims, state: AppState) {
    let (mut ws_sender, mut ws_receiver) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();

    let write_task = tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            if ws_sender.send(Message::Text(msg)).await.is_err() {
                break;
            }
        }
    });

    let mut active_meeting_id: Option<String> = None;
    let mut active_peer_id: Option<String> = None;
    let mut sfu_room: Option<Arc<RoomSfu>> = None;
    let mut sfu_peer: Option<SfuPeerHandle> = None;
    let mut in_waiting_room = false;

    while let Some(Ok(msg)) = ws_receiver.next().await {
        let Message::Text(txt) = msg else {
            continue;
        };
        if !state.check_rate_limit(&format!("mtg:{}", claims.sub), 1) {
            let _ = tx.send(
                serde_json::json!({ "type": "error", "message": "Rate limit exceeded" })
                    .to_string(),
            );
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) else {
            continue;
        };
        let msg_type = v.get("type").and_then(|t| t.as_str()).unwrap_or("");

        match msg_type {
            "ping" => {
                let _ = tx.send(
                    serde_json::json!({ "type": "pong", "ts": v.get("ts") }).to_string(),
                );
            }
            "join_meeting" => {
                let Some(meeting_key) = v.get("meeting_key").and_then(|s| s.as_str()) else {
                    let _ = tx.send(
                        serde_json::json!({ "type": "error", "message": "Missing meeting_key" })
                            .to_string(),
                    );
                    continue;
                };
                let passcode = v.get("passcode").and_then(|s| s.as_str()).unwrap_or("");
                let display_name = v
                    .get("name")
                    .and_then(|s| s.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&claims.name)
                    .to_string();

                let Ok(Some(meeting)) = state.db.get_meeting_by_id_or_code(meeting_key) else {
                    let _ = tx.send(
                        serde_json::json!({ "type": "error", "message": "Meeting not found" })
                            .to_string(),
                    );
                    continue;
                };

                if meeting.status == "ended" {
                    let _ = tx.send(
                        serde_json::json!({ "type": "error", "message": "This meeting has ended" })
                            .to_string(),
                    );
                    continue;
                }

                let is_host = meeting.host_id == claims.sub;
                if !is_host {
                    if let Some(ref hash) = meeting.passcode_hash {
                        if passcode.is_empty() || !verify_password(passcode, hash) {
                            let _ = tx.send(
                                serde_json::json!({
                                    "type": "error",
                                    "code": "invalid_passcode",
                                    "message": "Incorrect meeting passcode"
                                })
                                .to_string(),
                            );
                            continue;
                        }
                    }
                }

                // Get or create live room state
                let room_arc = state
                    .hub
                    .rooms
                    .entry(meeting.id.clone())
                    .or_insert_with(|| {
                        Arc::new(RwLock::new(MeetingRoomState {
                            meeting_id: meeting.id.clone(),
                            meeting_code: meeting.meeting_code.clone(),
                            title: meeting.title.clone(),
                            host_id: meeting.host_id.clone(),
                            host_name: meeting.host_name.clone(),
                            waiting_room_enabled: meeting.waiting_room,
                            mute_on_entry: meeting.mute_on_entry,
                            host_only_share: meeting.host_only_share,
                            allow_recording: meeting.allow_recording,
                            is_locked: meeting.is_locked,
                            recording_active: false,
                            recording_by_peer_id: None,
                            recording_by_name: None,
                            recording_consents: HashSet::new(),
                            participants: HashMap::new(),
                            waiting_room: HashMap::new(),
                            admitted_peers: HashMap::new(),
                            kicked_peers: HashSet::new(),
                            chat: Vec::new(),
                        }))
                    })
                    .clone();

                let avatar_color = state
                    .db
                    .get_user_by_id(&claims.sub)
                    .ok()
                    .flatten()
                    .map(|u| u.avatar_color)
                    .unwrap_or_else(|| "#81efcc".to_string());

                let peer_id = v
                    .get("peer_id")
                    .and_then(|s| s.as_str())
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| Uuid::new_v4().to_string());

                let mut room = room_arc.write().await;
                if room.kicked_peers.contains(&claims.sub) || room.kicked_peers.contains(&peer_id) {
                    let _ = tx.send(
                        serde_json::json!({ "type": "error", "message": "Removed by host" })
                            .to_string(),
                    );
                    continue;
                }
                let is_reconnecting = room
                    .admitted_peers
                    .get(&peer_id)
                    .is_some_and(|uid| uid == &claims.sub)
                    || room.participants.contains_key(&peer_id);

                if room.is_locked && !is_host && !is_reconnecting {
                    let _ = tx.send(
                        serde_json::json!({ "type": "error", "message": "Meeting is locked by the host" })
                            .to_string(),
                    );
                    continue;
                }

                let _ = state.db.update_meeting_flags(&meeting.id, Some("active"), None, None, None, None);

                active_meeting_id = Some(meeting.id.clone());
                active_peer_id = Some(peer_id.clone());

                if room.waiting_room_enabled && !is_host && !is_reconnecting {
                    in_waiting_room = true;
                    let w_info = WaitingEntryInfo {
                        peer_id: peer_id.clone(),
                        user_id: claims.sub.clone(),
                        name: display_name.clone(),
                        avatar_color,
                        requested_at: chrono::Utc::now().to_rfc3339(),
                    };
                    room.waiting_room.insert(
                        peer_id.clone(),
                        WaitingEntry {
                            info: w_info,
                            ws_tx: tx.clone(),
                        },
                    );

                    let _ = tx.send(
                        serde_json::json!({
                            "type": "waiting_room",
                            "meeting_id": room.meeting_id,
                            "meeting_code": room.meeting_code,
                            "title": room.title,
                            "host_name": room.host_name,
                            "peer_id": peer_id,
                        })
                        .to_string(),
                    );

                    let waiting_list: Vec<WaitingEntryInfo> =
                        room.waiting_room.values().map(|w| w.info.clone()).collect();
                    let alert = serde_json::json!({
                        "type": "waiting_list_updated",
                        "waiting_room": waiting_list,
                    })
                    .to_string();
                    for p in room.participants.values() {
                        if p.info.role == "host" || p.info.role == "cohost" {
                            let _ = p.ws_tx.send(alert.clone());
                        }
                    }
                    continue;
                }

                // Direct admit (host, or waiting room disabled, or reconnecting peer)
                in_waiting_room = false;
                let role = if is_host {
                    "host".to_string()
                } else {
                    room.participants
                        .get(&peer_id)
                        .map(|p| p.info.role.clone())
                        .unwrap_or_else(|| "participant".to_string())
                };
                let p_info = ParticipantInfo {
                    peer_id: peer_id.clone(),
                    user_id: claims.sub.clone(),
                    name: display_name.clone(),
                    avatar_color,
                    role: role.clone(),
                    mic_on: !room.mute_on_entry || is_host,
                    cam_on: true,
                    screen_on: false,
                    hand_raised: false,
                    connected: true,
                };
                room.admitted_peers
                    .insert(peer_id.clone(), claims.sub.clone());
                room.participants.insert(
                    peer_id.clone(),
                    ParticipantEntry {
                        info: p_info.clone(),
                        ws_tx: tx.clone(),
                    },
                );
                let _ = state.db.record_history_join(
                    &Uuid::new_v4().to_string(),
                    &claims.sub,
                    &meeting.id,
                    &meeting.meeting_code,
                    &meeting.title,
                    &role,
                );
                let _ = state
                    .db
                    .update_user_profile(&claims.sub, None, Some("in_meeting"), None, None);

                let participants_list: Vec<ParticipantInfo> =
                    room.participants.values().map(|p| p.info.clone()).collect();
                let waiting_list: Vec<WaitingEntryInfo> = if role == "host" || role == "cohost" {
                    room.waiting_room.values().map(|w| w.info.clone()).collect()
                } else {
                    Vec::new()
                };

                let ice_servers = state.config.ice_servers_for_user(&claims.sub);
                let r_sfu = state.sfu.get_or_create_room(&meeting.id).await;
                let p_sfu = match state
                    .sfu
                    .create_peer(r_sfu.clone(), peer_id.clone(), tx.clone(), ice_servers.clone())
                    .await
                {
                    Ok(h) => h,
                    Err(e) => {
                        let _ = tx.send(
                            serde_json::json!({ "type": "error", "message": format!("SFU error: {e}") })
                                .to_string(),
                        );
                        continue;
                    }
                };
                sfu_room = Some(r_sfu);
                sfu_peer = Some(p_sfu);

                let _ = tx.send(
                    serde_json::json!({
                        "type": "joined_meeting",
                        "self_peer_id": peer_id,
                        "role": role,
                        "meeting": {
                            "id": room.meeting_id,
                            "meeting_code": room.meeting_code,
                            "title": room.title,
                            "host_id": room.host_id,
                            "host_name": room.host_name,
                            "waiting_room": room.waiting_room_enabled,
                            "mute_on_entry": room.mute_on_entry,
                            "host_only_share": room.host_only_share,
                            "allow_recording": room.allow_recording,
                            "is_locked": room.is_locked,
                        },
                        "participants": participants_list,
                        "waiting_room": waiting_list,
                        "chat_history": room.chat,
                        "ice_servers": ice_servers,
                        "recording_active": room.recording_active,
                        "recording_by_name": room.recording_by_name,
                    })
                    .to_string(),
                );

                // Notify other participants
                let joined_evt = serde_json::json!({
                    "type": "participant_joined",
                    "participant": p_info,
                })
                .to_string();
                for (pid, p) in &room.participants {
                    if pid != &peer_id {
                        let _ = p.ws_tx.send(joined_evt.clone());
                    }
                }
            }
            "admitted_ack" => {
                // When host admits a waiting user, waiting ws receives `admitted_ready` and finishes SFU setup
                if let (Some(mid), Some(pid)) = (&active_meeting_id, &active_peer_id) {
                    if in_waiting_room {
                        if let Some(room_arc) = state.hub.rooms.get(mid).map(|r| r.clone()) {
                            let room = room_arc.read().await;
                            if let Some(me) = room.participants.get(pid) {
                                in_waiting_room = false;
                                let ice_servers = state.config.ice_servers_for_user(&claims.sub);
                                let r_sfu = state.sfu.get_or_create_room(mid).await;
                                if let Ok(p_sfu) = state
                                    .sfu
                                    .create_peer(
                                        r_sfu.clone(),
                                        pid.clone(),
                                        tx.clone(),
                                        ice_servers.clone(),
                                    )
                                    .await
                                {
                                    sfu_room = Some(r_sfu);
                                    sfu_peer = Some(p_sfu);
                                    let participants_list: Vec<ParticipantInfo> =
                                        room.participants.values().map(|p| p.info.clone()).collect();
                                    let _ = tx.send(
                                        serde_json::json!({
                                            "type": "joined_meeting",
                                            "self_peer_id": pid,
                                            "role": me.info.role,
                                            "meeting": {
                                                "id": room.meeting_id,
                                                "meeting_code": room.meeting_code,
                                                "title": room.title,
                                                "host_id": room.host_id,
                                                "host_name": room.host_name,
                                                "waiting_room": room.waiting_room_enabled,
                                                "mute_on_entry": room.mute_on_entry,
                                                "host_only_share": room.host_only_share,
                                                "allow_recording": room.allow_recording,
                                                "is_locked": room.is_locked,
                                            },
                                            "participants": participants_list,
                                            "waiting_room": [],
                                            "chat_history": room.chat,
                                            "ice_servers": ice_servers,
                                            "recording_active": room.recording_active,
                                            "recording_by_name": room.recording_by_name,
                                        })
                                        .to_string(),
                                    );
                                }
                            }
                        }
                    }
                }
            }
            "rtc_offer" => {
                if let (Some(r), Some(p)) = (&sfu_room, &sfu_peer) {
                    if let Some(sdp) = v.get("sdp").and_then(|s| s.as_str()) {
                        let mids: Vec<String> = v
                            .get("video_mids")
                            .and_then(|a| a.as_array())
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|x| x.as_str().map(ToOwned::to_owned))
                                    .collect()
                            })
                            .unwrap_or_default();
                        if let Err(err) = SfuEngine::handle_client_offer(r, p, sdp.to_string(), mids).await {
                            let _ = tx.send(
                                serde_json::json!({ "type": "error", "message": format!("Offer failed: {err}") })
                                    .to_string(),
                            );
                        }
                    }
                }
            }
            "rtc_answer" => {
                if let Some(p) = &sfu_peer {
                    if let Some(sdp) = v.get("sdp").and_then(|s| s.as_str()) {
                        let _ = SfuEngine::handle_client_answer(p, sdp.to_string()).await;
                    }
                }
            }
            "ice_candidate" => {
                if let Some(p) = &sfu_peer {
                    if let Some(c_val) = v.get("candidate") {
                        if let Ok(cand) = serde_json::from_value::<RTCIceCandidateInit>(c_val.clone()) {
                            let _ = SfuEngine::handle_client_ice(p, cand).await;
                        }
                    }
                }
            }
            "media_state" => {
                if let (Some(mid), Some(pid)) = (&active_meeting_id, &active_peer_id) {
                    if let Some(room_arc) = state.hub.rooms.get(mid).map(|r| r.clone()) {
                        let mut room = room_arc.write().await;
                        let host_only = room.host_only_share;
                        if let Some(me) = room.participants.get_mut(pid) {
                            if let Some(m) = v.get("mic_on").and_then(|b| b.as_bool()) {
                                me.info.mic_on = m;
                            }
                            if let Some(c) = v.get("cam_on").and_then(|b| b.as_bool()) {
                                me.info.cam_on = c;
                            }
                            if let Some(s) = v.get("screen_on").and_then(|b| b.as_bool()) {
                                if s && host_only && me.info.role == "participant" {
                                    let _ = tx.send(
                                        serde_json::json!({
                                            "type": "error",
                                            "message": "Only host or co-host can share screen"
                                        })
                                        .to_string(),
                                    );
                                } else {
                                    me.info.screen_on = s;
                                }
                            }
                            let updated = me.info.clone();
                            let evt = serde_json::json!({
                                "type": "participant_updated",
                                "participant": updated,
                            })
                            .to_string();
                            for p in room.participants.values() {
                                let _ = p.ws_tx.send(evt.clone());
                            }
                        }
                    }
                }
            }
            "raise_hand" => {
                if let (Some(mid), Some(pid)) = (&active_meeting_id, &active_peer_id) {
                    if let Some(room_arc) = state.hub.rooms.get(mid).map(|r| r.clone()) {
                        let mut room = room_arc.write().await;
                        if let Some(me) = room.participants.get_mut(pid) {
                            me.info.hand_raised =
                                v.get("raised").and_then(|b| b.as_bool()).unwrap_or(false);
                            let evt = serde_json::json!({
                                "type": "participant_updated",
                                "participant": me.info.clone(),
                            })
                            .to_string();
                            for p in room.participants.values() {
                                let _ = p.ws_tx.send(evt.clone());
                            }
                        }
                    }
                }
            }
            "reaction" => {
                if let (Some(mid), Some(pid)) = (&active_meeting_id, &active_peer_id) {
                    if let Some(emoji) = v.get("emoji").and_then(|s| s.as_str()) {
                        if let Some(room_arc) = state.hub.rooms.get(mid).map(|r| r.clone()) {
                            let room = room_arc.read().await;
                            let sender_name = room
                                .participants
                                .get(pid)
                                .map(|p| p.info.name.clone())
                                .unwrap_or_else(|| claims.name.clone());
                            let evt = serde_json::json!({
                                "type": "reaction",
                                "peer_id": pid,
                                "name": sender_name,
                                "emoji": emoji.chars().take(8).collect::<String>(),
                            })
                            .to_string();
                            for p in room.participants.values() {
                                let _ = p.ws_tx.send(evt.clone());
                            }
                        }
                    }
                }
            }
            "meeting_chat" => {
                if let (Some(mid), Some(pid)) = (&active_meeting_id, &active_peer_id) {
                    if let Some(room_arc) = state.hub.rooms.get(mid).map(|r| r.clone()) {
                        let mut room = room_arc.write().await;
                        let sender_name = room
                            .participants
                            .get(pid)
                            .map(|p| p.info.name.clone())
                            .unwrap_or_else(|| claims.name.clone());
                        let body = v
                            .get("body")
                            .and_then(|s| s.as_str())
                            .unwrap_or("")
                            .trim()
                            .chars()
                            .take(2000)
                            .collect::<String>();
                        let to_peer_id = v
                            .get("to_peer_id")
                            .and_then(|s| s.as_str())
                            .filter(|s| !s.is_empty())
                            .map(ToOwned::to_owned);
                        let file_id = v.get("file_id").and_then(|s| s.as_str()).map(ToOwned::to_owned);
                        let file_name = v
                            .get("file_name")
                            .and_then(|s| s.as_str())
                            .map(ToOwned::to_owned);
                        let file_size = v.get("file_size").and_then(|n| n.as_i64());

                        if body.is_empty() && file_id.is_none() {
                            continue;
                        }
                        let chat_msg = MeetingChatMsg {
                            id: Uuid::new_v4().to_string(),
                            sender_id: pid.clone(),
                            sender_name,
                            to_peer_id: to_peer_id.clone(),
                            body,
                            file_id,
                            file_name,
                            file_size,
                            timestamp: chrono::Utc::now().to_rfc3339(),
                        };
                        room.chat.push(chat_msg.clone());
                        if room.chat.len() > 300 {
                            room.chat.remove(0);
                        }
                        let evt = serde_json::json!({
                            "type": "meeting_chat",
                            "message": chat_msg,
                        })
                        .to_string();
                        for (target_pid, p) in &room.participants {
                            if let Some(ref dm_target) = to_peer_id {
                                if target_pid == pid || target_pid == dm_target {
                                    let _ = p.ws_tx.send(evt.clone());
                                }
                            } else {
                                let _ = p.ws_tx.send(evt.clone());
                            }
                        }
                    }
                }
            }
            "recording_state" => {
                if let (Some(mid), Some(pid)) = (&active_meeting_id, &active_peer_id) {
                    if let Some(room_arc) = state.hub.rooms.get(mid).map(|r| r.clone()) {
                        let mut room = room_arc.write().await;
                        let is_privileged = room
                            .participants
                            .get(pid)
                            .is_some_and(|p| p.info.role == "host" || p.info.role == "cohost");
                        if !is_privileged || !room.allow_recording {
                            let _ = tx.send(
                                serde_json::json!({
                                    "type": "error",
                                    "message": "Recording requires host/co-host permission"
                                })
                                .to_string(),
                            );
                            continue;
                        }
                        let active = v.get("active").and_then(|b| b.as_bool()).unwrap_or(false);
                        let by_name = room
                            .participants
                            .get(pid)
                            .map(|p| p.info.name.clone())
                            .unwrap_or_else(|| claims.name.clone());
                        room.recording_active = active;
                        if active {
                            room.recording_by_peer_id = Some(pid.clone());
                            room.recording_by_name = Some(by_name.clone());
                            room.recording_consents.clear();
                            room.recording_consents.insert(pid.clone());
                        } else {
                            room.recording_by_peer_id = None;
                            room.recording_by_name = None;
                        }
                        let evt = serde_json::json!({
                            "type": "recording_status",
                            "active": active,
                            "by_peer_id": pid,
                            "by_name": by_name,
                            "consent_count": room.recording_consents.len(),
                        })
                        .to_string();
                        for p in room.participants.values() {
                            let _ = p.ws_tx.send(evt.clone());
                        }
                    }
                }
            }
            "recording_consent" => {
                if let (Some(mid), Some(pid)) = (&active_meeting_id, &active_peer_id) {
                    if let Some(room_arc) = state.hub.rooms.get(mid).map(|r| r.clone()) {
                        let mut room = room_arc.write().await;
                        if v.get("consented").and_then(|b| b.as_bool()).unwrap_or(false) {
                            room.recording_consents.insert(pid.clone());
                        }
                        let evt = serde_json::json!({
                            "type": "recording_status",
                            "active": room.recording_active,
                            "by_peer_id": room.recording_by_peer_id,
                            "by_name": room.recording_by_name,
                            "consent_count": room.recording_consents.len(),
                        })
                        .to_string();
                        for p in room.participants.values() {
                            let _ = p.ws_tx.send(evt.clone());
                        }
                    }
                }
            }
            "host_action" => {
                if let (Some(mid), Some(pid)) = (&active_meeting_id, &active_peer_id) {
                    handle_host_action(&state, mid, pid, &v).await;
                }
            }
            "leave_meeting" => {
                break;
            }
            _ => {}
        }
    }

    write_task.abort();

    if let (Some(mid), Some(pid)) = (active_meeting_id, active_peer_id) {
        let _ = state.db.record_history_leave(&claims.sub, &mid);
        let _ = state
            .db
            .update_user_profile(&claims.sub, None, Some("available"), None, None);
        state.sfu.remove_peer(&mid, &pid).await;

        if let Some(room_arc) = state.hub.rooms.get(&mid).map(|r| r.clone()) {
            let mut should_cleanup = false;
            {
                let mut room = room_arc.write().await;
                let was_waiting = room.waiting_room.remove(&pid).is_some();
                let was_participant = room.participants.remove(&pid).is_some();
                if was_waiting {
                    let waiting_list: Vec<WaitingEntryInfo> =
                        room.waiting_room.values().map(|w| w.info.clone()).collect();
                    let evt = serde_json::json!({
                        "type": "waiting_list_updated",
                        "waiting_room": waiting_list,
                    })
                    .to_string();
                    for p in room.participants.values() {
                        if p.info.role == "host" || p.info.role == "cohost" {
                            let _ = p.ws_tx.send(evt.clone());
                        }
                    }
                }
                if was_participant {
                    let evt = serde_json::json!({
                        "type": "participant_left",
                        "peer_id": pid,
                        "reason": "left",
                    })
                    .to_string();
                    for p in room.participants.values() {
                        let _ = p.ws_tx.send(evt.clone());
                    }
                }
                if room.participants.is_empty() && room.waiting_room.is_empty() {
                    should_cleanup = true;
                }
            }
            if should_cleanup {
                state.hub.rooms.remove(&mid);
                state.sfu.remove_room(&mid).await;
            }
        }
    }
}

async fn handle_host_action(
    state: &AppState,
    meeting_id: &str,
    actor_peer_id: &str,
    v: &serde_json::Value,
) {
    let Some(room_arc) = state.hub.rooms.get(meeting_id).map(|r| r.clone()) else {
        return;
    };
    let action = v.get("action").and_then(|s| s.as_str()).unwrap_or("");
    let target_pid = v.get("target_peer_id").and_then(|s| s.as_str());

    let mut end_room = false;
    {
        let mut room = room_arc.write().await;
        let Some(actor) = room.participants.get(actor_peer_id).cloned() else {
            return;
        };
        if actor.info.role != "host" && actor.info.role != "cohost" {
            let _ = actor.ws_tx.send(
                serde_json::json!({
                    "type": "error",
                    "message": "Host or co-host privileges required"
                })
                .to_string(),
            );
            return;
        }

        match action {
            "admit" => {
                if let Some(tid) = target_pid {
                    if let Some(w) = room.waiting_room.remove(tid) {
                        let p_info = ParticipantInfo {
                            peer_id: w.info.peer_id.clone(),
                            user_id: w.info.user_id.clone(),
                            name: w.info.name.clone(),
                            avatar_color: w.info.avatar_color.clone(),
                            role: "participant".to_string(),
                            mic_on: !room.mute_on_entry,
                            cam_on: true,
                            screen_on: false,
                            hand_raised: false,
                            connected: true,
                        };
                        let _ = state.db.record_history_join(
                            &Uuid::new_v4().to_string(),
                            &w.info.user_id,
                            &room.meeting_id,
                            &room.meeting_code,
                            &room.title,
                            "participant",
                        );
                        let _ = w.ws_tx.send(
                            serde_json::json!({ "type": "admitted" }).to_string(),
                        );
                        room.admitted_peers
                            .insert(w.info.peer_id.clone(), w.info.user_id.clone());
                        room.participants.insert(
                            w.info.peer_id.clone(),
                            ParticipantEntry {
                                info: p_info.clone(),
                                ws_tx: w.ws_tx,
                            },
                        );
                        let joined_evt = serde_json::json!({
                            "type": "participant_joined",
                            "participant": p_info,
                        })
                        .to_string();
                        for (pid, p) in &room.participants {
                            if pid != &w.info.peer_id {
                                let _ = p.ws_tx.send(joined_evt.clone());
                            }
                        }
                        notify_waiting_list(&room);
                    }
                }
            }
            "admit_all" => {
                let waiting: Vec<WaitingEntry> =
                    room.waiting_room.drain().map(|(_, v)| v).collect();
                for w in waiting {
                    let p_info = ParticipantInfo {
                        peer_id: w.info.peer_id.clone(),
                        user_id: w.info.user_id.clone(),
                        name: w.info.name.clone(),
                        avatar_color: w.info.avatar_color.clone(),
                        role: "participant".to_string(),
                        mic_on: !room.mute_on_entry,
                        cam_on: true,
                        screen_on: false,
                        hand_raised: false,
                        connected: true,
                    };
                    let _ = w
                        .ws_tx
                        .send(serde_json::json!({ "type": "admitted" }).to_string());
                    room.admitted_peers
                        .insert(w.info.peer_id.clone(), w.info.user_id.clone());
                    room.participants.insert(
                        w.info.peer_id.clone(),
                        ParticipantEntry {
                            info: p_info.clone(),
                            ws_tx: w.ws_tx,
                        },
                    );
                    let joined_evt = serde_json::json!({
                        "type": "participant_joined",
                        "participant": p_info,
                    })
                    .to_string();
                    for (pid, p) in &room.participants {
                        if pid != &w.info.peer_id {
                            let _ = p.ws_tx.send(joined_evt.clone());
                        }
                    }
                }
                notify_waiting_list(&room);
            }
            "deny" => {
                if let Some(tid) = target_pid {
                    if let Some(w) = room.waiting_room.remove(tid) {
                        let _ = w.ws_tx.send(
                            serde_json::json!({
                                "type": "waiting_denied",
                                "reason": "Host declined entry"
                            })
                            .to_string(),
                        );
                        notify_waiting_list(&room);
                    }
                }
            }
            "mute" => {
                if let Some(tid) = target_pid {
                    let updated = room.participants.get_mut(tid).map(|t| {
                        t.info.mic_on = false;
                        let _ = t.ws_tx.send(
                            serde_json::json!({
                                "type": "force_mute",
                                "by_name": actor.info.name,
                            })
                            .to_string(),
                        );
                        t.info.clone()
                    });
                    if let Some(u) = updated {
                        broadcast_participant_update(&room, &u);
                    }
                }
            }
            "mute_all" => {
                let mut updated = Vec::new();
                for (pid, p) in room.participants.iter_mut() {
                    if pid != actor_peer_id && p.info.role != "host" {
                        p.info.mic_on = false;
                        let _ = p.ws_tx.send(
                            serde_json::json!({
                                "type": "force_mute",
                                "by_name": actor.info.name,
                            })
                            .to_string(),
                        );
                        updated.push(p.info.clone());
                    }
                }
                for u in updated {
                    broadcast_participant_update(&room, &u);
                }
            }
            "disable_video" => {
                if let Some(tid) = target_pid {
                    let updated = room.participants.get_mut(tid).map(|t| {
                        t.info.cam_on = false;
                        let _ = t.ws_tx.send(
                            serde_json::json!({
                                "type": "force_video_off",
                                "by_name": actor.info.name,
                            })
                            .to_string(),
                        );
                        t.info.clone()
                    });
                    if let Some(u) = updated {
                        broadcast_participant_update(&room, &u);
                    }
                }
            }
            "promote_cohost" | "demote_cohost" => {
                if actor.info.role == "host" {
                    if let Some(tid) = target_pid {
                        let updated = room.participants.get_mut(tid).and_then(|t| {
                            if t.info.role != "host" {
                                t.info.role = if action == "promote_cohost" {
                                    "cohost".to_string()
                                } else {
                                    "participant".to_string()
                                };
                                Some(t.info.clone())
                            } else {
                                None
                            }
                        });
                        if let Some(u) = updated {
                            broadcast_participant_update(&room, &u);
                        }
                    }
                }
            }
            "kick" => {
                if let Some(tid) = target_pid {
                    room.admitted_peers.remove(tid);
                    room.kicked_peers.insert(tid.to_string());
                    if let Some(removed) = room.participants.remove(tid) {
                        room.kicked_peers.insert(removed.info.user_id.clone());
                        let _ = removed.ws_tx.send(
                            serde_json::json!({
                                "type": "kicked",
                                "reason": "Removed by host"
                            })
                            .to_string(),
                        );
                        let evt = serde_json::json!({
                            "type": "participant_left",
                            "peer_id": tid,
                            "reason": "removed",
                        })
                        .to_string();
                        for p in room.participants.values() {
                            let _ = p.ws_tx.send(evt.clone());
                        }
                        let sfu = state.sfu.clone();
                        let mid_s = meeting_id.to_string();
                        let tid_s = tid.to_string();
                        tokio::spawn(async move {
                            sfu.remove_peer(&mid_s, &tid_s).await;
                        });
                    }
                }
            }
            "lock" | "unlock" => {
                room.is_locked = action == "lock";
                let _ = state.db.update_meeting_flags(
                    meeting_id,
                    None,
                    None,
                    Some(room.is_locked),
                    None,
                    None,
                );
                broadcast_meeting_settings(&room);
            }
            "waiting_room_on" | "waiting_room_off" => {
                room.waiting_room_enabled = action == "waiting_room_on";
                let _ = state.db.update_meeting_flags(
                    meeting_id,
                    None,
                    Some(room.waiting_room_enabled),
                    None,
                    None,
                    None,
                );
                broadcast_meeting_settings(&room);
            }
            "host_only_share_on" | "host_only_share_off" => {
                room.host_only_share = action == "host_only_share_on";
                let _ = state.db.update_meeting_flags(
                    meeting_id,
                    None,
                    None,
                    None,
                    Some(room.host_only_share),
                    None,
                );
                broadcast_meeting_settings(&room);
            }
            "end_meeting" => {
                let evt = serde_json::json!({
                    "type": "meeting_ended",
                    "by_name": actor.info.name,
                })
                .to_string();
                for p in room.participants.values() {
                    let _ = p.ws_tx.send(evt.clone());
                }
                for w in room.waiting_room.values() {
                    let _ = w.ws_tx.send(evt.clone());
                }
                room.participants.clear();
                room.waiting_room.clear();
                let _ = state
                    .db
                    .update_meeting_flags(meeting_id, Some("ended"), None, None, None, None);
                end_room = true;
            }
            _ => {}
        }
    }

    if end_room {
        state.hub.rooms.remove(meeting_id);
        state.sfu.remove_room(meeting_id).await;
    }
}

fn notify_waiting_list(room: &MeetingRoomState) {
    let list: Vec<WaitingEntryInfo> =
        room.waiting_room.values().map(|w| w.info.clone()).collect();
    let evt = serde_json::json!({
        "type": "waiting_list_updated",
        "waiting_room": list,
    })
    .to_string();
    for p in room.participants.values() {
        if p.info.role == "host" || p.info.role == "cohost" {
            let _ = p.ws_tx.send(evt.clone());
        }
    }
}

fn broadcast_participant_update(room: &MeetingRoomState, info: &ParticipantInfo) {
    let evt = serde_json::json!({
        "type": "participant_updated",
        "participant": info,
    })
    .to_string();
    for p in room.participants.values() {
        let _ = p.ws_tx.send(evt.clone());
    }
}

fn broadcast_meeting_settings(room: &MeetingRoomState) {
    let evt = serde_json::json!({
        "type": "meeting_settings_updated",
        "waiting_room": room.waiting_room_enabled,
        "is_locked": room.is_locked,
        "host_only_share": room.host_only_share,
        "mute_on_entry": room.mute_on_entry,
        "allow_recording": room.allow_recording,
    })
    .to_string();
    for p in room.participants.values() {
        let _ = p.ws_tx.send(evt.clone());
    }
}
