use axum::{
    body::Body,
    extract::{Multipart, Path, Query, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use rand::Rng;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::auth::{hash_password, sign_token, verify_password, AuthUser, Claims};
use crate::AppState;

fn random_pmi() -> String {
    let mut rng = rand::thread_rng();
    let a: u16 = rng.gen_range(100..=999);
    let b: u16 = rng.gen_range(100..=999);
    let c: u16 = rng.gen_range(1000..=9999);
    format!("{a}-{b}-{c}")
}

fn pick_avatar_color(seed: &str) -> String {
    const PALETTE: &[&str] = &[
        "#81efcc", "#afadff", "#77c7ff", "#f6b87e", "#f38ca6", "#a8e68f",
    ];
    let idx = seed.bytes().fold(0usize, |acc, b| acc.wrapping_add(b as usize)) % PALETTE.len();
    PALETTE[idx].to_string()
}

fn err_json(status: StatusCode, msg: &str) -> Response {
    (status, Json(serde_json::json!({ "error": msg }))).into_response()
}

pub async fn health(State(state): State<AppState>) -> impl IntoResponse {
    Json(serde_json::json!({
        "status": "ok",
        "service": "duet-server",
        "version": "2.0.0",
        "active_rooms": state.hub.rooms.len(),
        "blood_core": true,
    }))
}

#[derive(Deserialize)]
pub struct RegisterReq {
    pub email: String,
    pub password: String,
    pub display_name: String,
}

pub async fn register(
    State(state): State<AppState>,
    Json(req): Json<RegisterReq>,
) -> impl IntoResponse {
    let email = req.email.trim().to_lowercase();
    let name = req.display_name.trim().to_string();
    if email.is_empty() || !email.contains('@') || req.password.len() < 6 || name.is_empty() {
        return err_json(
            StatusCode::BAD_REQUEST,
            "Provide a valid email, display name, and password (6+ chars).",
        );
    }
    if let Ok(Some(_)) = state.db.get_user_auth_by_email(&email) {
        return err_json(StatusCode::CONFLICT, "An account with this email already exists.");
    }
    let Ok(pw_hash) = hash_password(&req.password) else {
        return err_json(StatusCode::INTERNAL_SERVER_ERROR, "Password hash error");
    };
    let id = Uuid::new_v4().to_string();
    let pmi = random_pmi();
    let color = pick_avatar_color(&email);
    let default_settings = serde_json::json!({
        "theme": "dark",
        "hd_video": true,
        "mirror_self": true,
        "echo_cancellation": true,
        "noise_suppression": true,
        "waiting_room_default": true,
        "notifications_enabled": true,
        "audio_output": "speaker"
    })
    .to_string();

    let Ok(user) = state
        .db
        .create_user(&id, &email, &pw_hash, &name, &color, &pmi, &default_settings)
    else {
        return err_json(StatusCode::INTERNAL_SERVER_ERROR, "Failed to create account");
    };

    // Also create a default PMI meeting row for convenience
    let _ = state.db.create_meeting(
        &format!("pmi-{}", user.id),
        &pmi,
        &user.id,
        &user.display_name,
        &format!("{}'s Personal Meeting Room", user.display_name),
        None,
        &chrono::Utc::now().to_rfc3339(),
        60,
        true,
        false,
        false,
        true,
        true,
        "scheduled",
    );

    let claims = Claims {
        sub: user.id.clone(),
        email: user.email.clone(),
        name: user.display_name.clone(),
        is_guest: false,
        exp: chrono::Utc::now().timestamp() + 86400 * 7,
    };
    let Ok(token) = sign_token(&state.config.jwt_secret, &claims) else {
        return err_json(StatusCode::INTERNAL_SERVER_ERROR, "Token generation failed");
    };

    (
        StatusCode::CREATED,
        Json(serde_json::json!({ "token": token, "user": user })),
    )
        .into_response()
}

#[derive(Deserialize)]
pub struct LoginReq {
    pub email: String,
    pub password: String,
}

pub async fn login(State(state): State<AppState>, Json(req): Json<LoginReq>) -> impl IntoResponse {
    let email = req.email.trim().to_lowercase();
    let Ok(Some((user, pw_hash))) = state.db.get_user_auth_by_email(&email) else {
        return err_json(StatusCode::UNAUTHORIZED, "Invalid email or password");
    };
    if !verify_password(&req.password, &pw_hash) {
        return err_json(StatusCode::UNAUTHORIZED, "Invalid email or password");
    }
    let claims = Claims {
        sub: user.id.clone(),
        email: user.email.clone(),
        name: user.display_name.clone(),
        is_guest: false,
        exp: chrono::Utc::now().timestamp() + 86400 * 7,
    };
    let Ok(token) = sign_token(&state.config.jwt_secret, &claims) else {
        return err_json(StatusCode::INTERNAL_SERVER_ERROR, "Token error");
    };
    Json(serde_json::json!({ "token": token, "user": user })).into_response()
}

#[derive(Deserialize)]
pub struct GuestReq {
    pub display_name: String,
}

pub async fn guest_session(
    State(state): State<AppState>,
    Json(req): Json<GuestReq>,
) -> impl IntoResponse {
    let name = req.display_name.trim().to_string();
    let final_name = if name.is_empty() {
        "Guest".to_string()
    } else {
        name.chars().take(48).collect()
    };
    let id = format!("guest-{}", Uuid::new_v4());
    let pmi = random_pmi();
    let color = pick_avatar_color(&id);
    let claims = Claims {
        sub: id.clone(),
        email: format!("{id}@guest.duet"),
        name: final_name.clone(),
        is_guest: true,
        exp: chrono::Utc::now().timestamp() + 86400,
    };
    let Ok(token) = sign_token(&state.config.jwt_secret, &claims) else {
        return err_json(StatusCode::INTERNAL_SERVER_ERROR, "Token error");
    };
    Json(serde_json::json!({
        "token": token,
        "user": {
            "id": id,
            "email": claims.email,
            "display_name": final_name,
            "avatar_color": color,
            "personal_meeting_id": pmi,
            "status": "available",
            "settings_json": "{}",
            "is_guest": true
        }
    }))
    .into_response()
}

pub async fn get_profile(State(state): State<AppState>, auth: AuthUser) -> impl IntoResponse {
    if auth.claims.is_guest {
        return Json(serde_json::json!({
            "id": auth.claims.sub,
            "email": auth.claims.email,
            "display_name": auth.claims.name,
            "is_guest": true,
        }))
        .into_response();
    }
    match state.db.get_user_by_id(&auth.claims.sub) {
        Ok(Some(u)) => Json(u).into_response(),
        _ => err_json(StatusCode::NOT_FOUND, "User not found"),
    }
}

#[derive(Deserialize)]
pub struct UpdateProfileReq {
    pub display_name: Option<String>,
    pub status: Option<String>,
    pub avatar_color: Option<String>,
    pub settings_json: Option<String>,
}

pub async fn update_profile(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<UpdateProfileReq>,
) -> impl IntoResponse {
    if auth.claims.is_guest {
        return err_json(StatusCode::FORBIDDEN, "Sign in to save profile settings");
    }
    match state.db.update_user_profile(
        &auth.claims.sub,
        req.display_name.as_deref(),
        req.status.as_deref(),
        req.avatar_color.as_deref(),
        req.settings_json.as_deref(),
    ) {
        Ok(Some(u)) => {
            if let Some(st) = req.status {
                state.hub.broadcast_global(
                    &serde_json::json!({
                        "type": "presence_update",
                        "user_id": u.id,
                        "status": st,
                    })
                    .to_string(),
                );
            }
            Json(u).into_response()
        }
        _ => err_json(StatusCode::NOT_FOUND, "User not found"),
    }
}

#[derive(Deserialize)]
pub struct SearchQuery {
    pub q: Option<String>,
}

pub async fn search_users(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(q): Query<SearchQuery>,
) -> impl IntoResponse {
    let query = q.q.unwrap_or_default();
    match state.db.search_users(&query, &auth.claims.sub) {
        Ok(users) => Json(serde_json::json!({ "users": users })).into_response(),
        Err(_) => err_json(StatusCode::INTERNAL_SERVER_ERROR, "Search failed"),
    }
}

pub async fn list_contacts(State(state): State<AppState>, auth: AuthUser) -> impl IntoResponse {
    match state.db.list_contacts(&auth.claims.sub) {
        Ok(contacts) => Json(serde_json::json!({ "contacts": contacts })).into_response(),
        Err(_) => err_json(StatusCode::INTERNAL_SERVER_ERROR, "Failed to load contacts"),
    }
}

#[derive(Deserialize)]
pub struct AddContactReq {
    pub contact_user_id: String,
}

pub async fn add_contact(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<AddContactReq>,
) -> impl IntoResponse {
    if req.contact_user_id == auth.claims.sub {
        return err_json(StatusCode::BAD_REQUEST, "Cannot add yourself");
    }
    let Ok(Some(_)) = state.db.get_user_by_id(&req.contact_user_id) else {
        return err_json(StatusCode::NOT_FOUND, "Contact user not found");
    };
    if state.db.add_contact(&auth.claims.sub, &req.contact_user_id).is_err() {
        return err_json(StatusCode::INTERNAL_SERVER_ERROR, "Failed to add contact");
    }
    list_contacts(State(state), auth).await.into_response()
}

pub async fn remove_contact(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(contact_id): Path<String>,
) -> impl IntoResponse {
    let _ = state.db.remove_contact(&auth.claims.sub, &contact_id);
    Json(serde_json::json!({ "removed": true }))
}

#[derive(Deserialize)]
pub struct CreateMeetingReq {
    pub title: Option<String>,
    pub passcode: Option<String>,
    pub start_at: Option<String>,
    pub duration_min: Option<i64>,
    pub waiting_room: Option<bool>,
    pub mute_on_entry: Option<bool>,
    pub host_only_share: Option<bool>,
    pub allow_recording: Option<bool>,
    pub use_pmi: Option<bool>,
}

pub async fn create_meeting(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<CreateMeetingReq>,
) -> impl IntoResponse {
    let meeting_code = if req.use_pmi.unwrap_or(false) {
        if let Ok(Some(u)) = state.db.get_user_by_id(&auth.claims.sub) {
            u.personal_meeting_id
        } else {
            random_pmi()
        }
    } else {
        random_pmi()
    };

    // Normalize via Blood core formatter
    let formatted_code =
        duet_blood_ffi::format_meeting_id(&meeting_code).unwrap_or(meeting_code);

    let passcode_hash = req
        .passcode
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|p| hash_password(p).ok());

    let id = Uuid::new_v4().to_string();
    let title = req
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("DUET Meeting")
        .to_string();
    let start_at = req
        .start_at
        .unwrap_or_else(|| chrono::Utc::now().to_rfc3339());
    let duration_min = req.duration_min.unwrap_or(30).clamp(5, 1440);

    match state.db.create_meeting(
        &id,
        &formatted_code,
        &auth.claims.sub,
        &auth.claims.name,
        &title,
        passcode_hash.as_deref(),
        &start_at,
        duration_min,
        req.waiting_room.unwrap_or(true),
        req.mute_on_entry.unwrap_or(false),
        req.host_only_share.unwrap_or(false),
        req.allow_recording.unwrap_or(true),
        req.use_pmi.unwrap_or(false),
        "scheduled",
    ) {
        Ok(m) => {
            let invite_url = format!("{}/?join={}", state.config.public_base_url, m.meeting_code);
            (
                StatusCode::CREATED,
                Json(serde_json::json!({
                    "meeting": m,
                    "invite_url": invite_url,
                })),
            )
                .into_response()
        }
        Err(_) => err_json(StatusCode::INTERNAL_SERVER_ERROR, "Could not create meeting"),
    }
}

pub async fn list_meetings(State(state): State<AppState>, auth: AuthUser) -> impl IntoResponse {
    match state.db.list_meetings_for_user(&auth.claims.sub) {
        Ok(meetings) => Json(serde_json::json!({ "meetings": meetings })).into_response(),
        Err(_) => err_json(StatusCode::INTERNAL_SERVER_ERROR, "Failed to list meetings"),
    }
}

pub async fn get_meeting(
    State(state): State<AppState>,
    _auth: AuthUser,
    Path(key): Path<String>,
) -> impl IntoResponse {
    match state.db.get_meeting_by_id_or_code(&key) {
        Ok(Some(mut m)) => {
            m.passcode_hash = None;
            Json(serde_json::json!({
                "meeting": m,
                "invite_url": format!("{}/?join={}", state.config.public_base_url, m.meeting_code),
            }))
            .into_response()
        }
        _ => err_json(StatusCode::NOT_FOUND, "Meeting not found"),
    }
}

pub async fn delete_meeting(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match state.db.delete_meeting(&id, &auth.claims.sub) {
        Ok(n) if n > 0 => Json(serde_json::json!({ "deleted": true })).into_response(),
        _ => err_json(StatusCode::NOT_FOUND, "Meeting not found or unauthorized"),
    }
}

pub async fn meeting_ics(
    State(state): State<AppState>,
    Path(key): Path<String>,
) -> impl IntoResponse {
    let Ok(Some(m)) = state.db.get_meeting_by_id_or_code(&key) else {
        return err_json(StatusCode::NOT_FOUND, "Meeting not found");
    };
    let start_dt = chrono::DateTime::parse_from_rfc3339(&m.start_at)
        .map(|d| d.with_timezone(&chrono::Utc))
        .unwrap_or_else(|_| chrono::Utc::now());
    let end_dt = start_dt + chrono::Duration::minutes(m.duration_min);
    let join_url = format!("{}/?join={}", state.config.public_base_url, m.meeting_code);
    let ics = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//DUET//Video Conferencing//EN\r\nBEGIN:VEVENT\r\nUID:{}@duet.calls\r\nDTSTAMP:{}\r\nDTSTART:{}\r\nDTEND:{}\r\nSUMMARY:{}\r\nDESCRIPTION:Join DUET Meeting {}\\nLink: {}\r\nLOCATION:{}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        m.id,
        chrono::Utc::now().format("%Y%m%dT%H%M%SZ"),
        start_dt.format("%Y%m%dT%H%M%SZ"),
        end_dt.format("%Y%m%dT%H%M%SZ"),
        m.title.replace('\n', " "),
        m.meeting_code,
        join_url,
        join_url
    );
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/calendar; charset=utf-8")
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"duet-{}.ics\"", m.meeting_code),
        )
        .body(Body::from(ics))
        .unwrap()
}

pub async fn list_history(State(state): State<AppState>, auth: AuthUser) -> impl IntoResponse {
    match state.db.list_history(&auth.claims.sub) {
        Ok(history) => Json(serde_json::json!({ "history": history })).into_response(),
        Err(_) => err_json(StatusCode::INTERNAL_SERVER_ERROR, "Failed to load history"),
    }
}

pub async fn list_channels(State(state): State<AppState>, _auth: AuthUser) -> impl IntoResponse {
    match state.db.list_channels() {
        Ok(channels) => Json(serde_json::json!({ "channels": channels })).into_response(),
        Err(_) => err_json(StatusCode::INTERNAL_SERVER_ERROR, "Failed to load channels"),
    }
}

#[derive(Deserialize)]
pub struct OpenDmReq {
    pub target_user_id: String,
    pub target_name: Option<String>,
}

pub async fn open_dm(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<OpenDmReq>,
) -> impl IntoResponse {
    let mut ids = [auth.claims.sub.as_str(), req.target_user_id.as_str()];
    ids.sort();
    let ch_id = format!("dm:{}:{}", ids[0], ids[1]);
    let ch_name = req
        .target_name
        .unwrap_or_else(|| "Direct Message".to_string());
    let _ = state.db.ensure_channel(&ch_id, &ch_name, "dm");
    Json(serde_json::json!({ "channel_id": ch_id, "name": ch_name }))
}

pub async fn list_channel_messages(
    State(state): State<AppState>,
    _auth: AuthUser,
    Path(channel_id): Path<String>,
) -> impl IntoResponse {
    match state.db.list_chat_messages(&channel_id, 100) {
        Ok(messages) => Json(serde_json::json!({ "messages": messages })).into_response(),
        Err(_) => err_json(StatusCode::INTERNAL_SERVER_ERROR, "Failed to load messages"),
    }
}

pub async fn upload_file(
    State(state): State<AppState>,
    auth: AuthUser,
    mut multipart: Multipart,
) -> impl IntoResponse {
    let files_dir = state.config.data_dir.join("files");
    let _ = std::fs::create_dir_all(&files_dir);

    while let Ok(Some(field)) = multipart.next_field().await {
        if field.name() != Some("file") {
            continue;
        }
        let orig_name = field
            .file_name()
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| "shared-file.bin".to_string());
        let mime = field
            .content_type()
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| "application/octet-stream".to_string());
        let Ok(bytes) = field.bytes().await else {
            return err_json(StatusCode::BAD_REQUEST, "Could not read uploaded file");
        };
        if bytes.is_empty() || bytes.len() > 25 * 1024 * 1024 {
            return err_json(StatusCode::BAD_REQUEST, "File must be between 1 byte and 25 MB");
        }

        let id = Uuid::new_v4().to_string();
        let disk_name = format!("{id}.bin");
        let sha = hex::encode(Sha256::digest(&bytes));
        if std::fs::write(files_dir.join(&disk_name), &bytes).is_err() {
            return err_json(StatusCode::INTERNAL_SERVER_ERROR, "Failed to store file");
        }

        match state.db.insert_file(
            &id,
            &auth.claims.sub,
            &auth.claims.name,
            &orig_name,
            &mime,
            bytes.len() as i64,
            &sha,
            &disk_name,
        ) {
            Ok(row) => return (StatusCode::CREATED, Json(serde_json::json!({ "file": row }))).into_response(),
            Err(_) => return err_json(StatusCode::INTERNAL_SERVER_ERROR, "DB error saving file"),
        }
    }
    err_json(StatusCode::BAD_REQUEST, "Missing 'file' form field")
}

pub async fn download_file(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let Ok(Some(row)) = state.db.get_file(&id) else {
        return err_json(StatusCode::NOT_FOUND, "File not found");
    };
    let path = state.config.data_dir.join("files").join(&row.disk_name);
    let Ok(bytes) = std::fs::read(path) else {
        return err_json(StatusCode::NOT_FOUND, "File payload missing");
    };
    let safe_name = row.original_name.replace('"', "");
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, row.mime_type)
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{safe_name}\""),
        )
        .body(Body::from(bytes))
        .unwrap()
}

pub async fn upload_recording(
    State(state): State<AppState>,
    auth: AuthUser,
    mut multipart: Multipart,
) -> impl IntoResponse {
    let rec_dir = state.config.data_dir.join("recordings");
    let _ = std::fs::create_dir_all(&rec_dir);

    let mut meeting_id = String::new();
    let mut meeting_title = "DUET Recording".to_string();
    let mut duration_sec = 0i64;
    let mut consent_count = 1i64;
    let mut file_bytes: Option<Vec<u8>> = None;
    let mut mime_type = "video/webm".to_string();

    while let Ok(Some(field)) = multipart.next_field().await {
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "meeting_id" => {
                if let Ok(t) = field.text().await {
                    meeting_id = t;
                }
            }
            "meeting_title" => {
                if let Ok(t) = field.text().await {
                    if !t.trim().is_empty() {
                        meeting_title = t;
                    }
                }
            }
            "duration_sec" => {
                if let Ok(t) = field.text().await {
                    duration_sec = t.trim().parse().unwrap_or(0);
                }
            }
            "consent_count" => {
                if let Ok(t) = field.text().await {
                    consent_count = t.trim().parse().unwrap_or(1);
                }
            }
            "recording" => {
                if let Some(ct) = field.content_type() {
                    mime_type = ct.to_string();
                }
                if let Ok(b) = field.bytes().await {
                    file_bytes = Some(b.to_vec());
                }
            }
            _ => {}
        }
    }

    let Some(bytes) = file_bytes else {
        return err_json(StatusCode::BAD_REQUEST, "Missing recording file");
    };
    if bytes.is_empty() || bytes.len() > 150 * 1024 * 1024 {
        return err_json(StatusCode::BAD_REQUEST, "Invalid recording size");
    }

    let id = Uuid::new_v4().to_string();
    let filename = format!("{id}.webm");
    if std::fs::write(rec_dir.join(&filename), &bytes).is_err() {
        return err_json(StatusCode::INTERNAL_SERVER_ERROR, "Failed to write recording");
    }

    match state.db.insert_recording(
        &id,
        &meeting_id,
        &meeting_title,
        &auth.claims.sub,
        &auth.claims.name,
        &filename,
        &mime_type,
        duration_sec,
        bytes.len() as i64,
        consent_count,
    ) {
        Ok(rec) => (
            StatusCode::CREATED,
            Json(serde_json::json!({ "recording": rec })),
        )
            .into_response(),
        Err(_) => err_json(StatusCode::INTERNAL_SERVER_ERROR, "DB error saving recording"),
    }
}

pub async fn list_recordings(State(state): State<AppState>, auth: AuthUser) -> impl IntoResponse {
    match state.db.list_recordings(&auth.claims.sub) {
        Ok(recordings) => Json(serde_json::json!({ "recordings": recordings })).into_response(),
        Err(_) => err_json(StatusCode::INTERNAL_SERVER_ERROR, "Failed to list recordings"),
    }
}

pub async fn stream_recording(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let Ok(Some(rec)) = state.db.get_recording(&id) else {
        return err_json(StatusCode::NOT_FOUND, "Recording not found");
    };
    let path = state.config.data_dir.join("recordings").join(&rec.filename);
    let Ok(bytes) = std::fs::read(path) else {
        return err_json(StatusCode::NOT_FOUND, "Recording file missing");
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, rec.mime_type)
        .header(header::ACCEPT_RANGES, "bytes")
        .body(Body::from(bytes))
        .unwrap()
}

pub async fn delete_recording(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> impl IntoResponse {
    if let Ok(Some(rec)) = state.db.delete_recording(&id, &auth.claims.sub) {
        let _ = std::fs::remove_file(state.config.data_dir.join("recordings").join(rec.filename));
        Json(serde_json::json!({ "deleted": true })).into_response()
    } else {
        err_json(StatusCode::NOT_FOUND, "Recording not found")
    }
}

pub async fn ice_config(State(state): State<AppState>, auth: AuthUser) -> impl IntoResponse {
    Json(serde_json::json!({
        "ice_servers": state.config.ice_servers_for_user(&auth.claims.sub),
    }))
}

#[derive(Deserialize)]
pub struct AudioAnalyzeReq {
    pub samples: Vec<i16>,
}

pub async fn analyze_audio(
    _auth: AuthUser,
    Json(req): Json<AudioAnalyzeReq>,
) -> impl IntoResponse {
    match duet_blood_ffi::analyze_pcm16(&req.samples) {
        Some(m) => Json(serde_json::json!({
            "rms_x1000": m.rms_x1000,
            "peak": m.peak,
            "speech_score_x1000": m.speech_score_x1000,
            "clipping": m.clipping,
        }))
        .into_response(),
        None => err_json(StatusCode::BAD_REQUEST, "Empty sample buffer"),
    }
}
