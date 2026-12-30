mod auth;
mod config;
mod db;
mod google_oauth;
mod routes;
mod sfu;
mod ws;

use axum::{
    extract::DefaultBodyLimit,
    routing::{delete, get, patch, post},
    Router,
};
use std::sync::Arc;
use std::time::Instant;
use tower_http::cors::{Any, CorsLayer};
use tower_http::services::ServeDir;

use config::AppConfig;
use db::Database;
use duet_blood_ffi::{BloodRateLimiter, RateDecision};
use google_oauth::GoogleOAuthService;
use sfu::SfuEngine;
use ws::SignalingHub;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub db: Database,
    pub sfu: Arc<SfuEngine>,
    pub hub: Arc<SignalingHub>,
    pub rate_limiter: Arc<BloodRateLimiter>,
    pub google_oauth: Arc<GoogleOAuthService>,
    pub started_at: Instant,
}

impl AppState {
    pub fn check_rate_limit(&self, key: &str, weight: u64) -> bool {
        let now_ns = self.started_at.elapsed().as_nanos() as u64 + 1_000_000_000;
        matches!(
            self.rate_limiter.check(key, now_ns, weight),
            RateDecision::Allowed
        )
    }
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "duet_server=info,tower_http=info".into()),
        )
        .init();

    let config = Arc::new(AppConfig::from_env());
    let db = Database::open(&config.db_path).expect("failed to initialize SQLite database");
    let sfu = Arc::new(SfuEngine::new().expect("failed to initialize WebRTC SFU engine"));
    let hub = Arc::new(SignalingHub::new());
    let rate_limiter = Arc::new(
        BloodRateLimiter::new(120, 240, 10_000)
            .expect("failed to initialize Blood GCRA rate limiter"),
    );
    let google_oauth = Arc::new(GoogleOAuthService::new());

    let state = AppState {
        config: config.clone(),
        db,
        sfu,
        hub,
        rate_limiter,
        google_oauth,
        started_at: Instant::now(),
    };

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    let api = Router::new()
        .route("/api/health", get(routes::health))
        .route("/api/auth/register", post(routes::register))
        .route("/api/auth/login", post(routes::login))
        .route("/api/auth/guest", post(routes::guest_session))
        .route("/api/auth/logout", post(routes::logout))
        .route("/api/auth/google/config", get(routes::google_config))
        .route("/api/auth/google", post(routes::google_auth))
        .route("/api/auth/google/start", get(routes::google_oauth_start))
        .route("/api/auth/google/callback", get(routes::google_oauth_callback))
        .route("/api/profile", get(routes::get_profile))
        .route("/api/profile", patch(routes::update_profile))
        .route("/api/users/search", get(routes::search_users))
        .route("/api/contacts", get(routes::list_contacts))
        .route("/api/contacts", post(routes::add_contact))
        .route("/api/contacts/:contact_id", delete(routes::remove_contact))
        .route("/api/meetings", get(routes::list_meetings))
        .route("/api/meetings", post(routes::create_meeting))
        .route(
            "/api/meetings/:key",
            get(routes::get_meeting).delete(routes::delete_meeting),
        )
        .route("/api/meetings/:key/ics", get(routes::meeting_ics))
        .route("/api/history", get(routes::list_history))
        .route("/api/chat/channels", get(routes::list_channels))
        .route("/api/chat/dm", post(routes::open_dm))
        .route(
            "/api/chat/channels/:id/messages",
            get(routes::list_channel_messages),
        )
        .route("/api/files/upload", post(routes::upload_file))
        .route("/api/files/:id", get(routes::download_file))
        .route("/api/recordings", get(routes::list_recordings))
        .route("/api/recordings/upload", post(routes::upload_recording))
        .route("/api/recordings/:id/stream", get(routes::stream_recording))
        .route("/api/recordings/:id", delete(routes::delete_recording))
        .route("/api/rtc/ice-config", get(routes::ice_config))
        .route("/api/audio/analyze", post(routes::analyze_audio))
        .route("/ws/global", get(ws::ws_global_handler))
        .route("/ws/meeting", get(ws::ws_meeting_handler))
        .layer(DefaultBodyLimit::max(160 * 1024 * 1024))
        .layer(cors)
        .with_state(state);

    let app = if config.web_dir.exists() {
        api.fallback_service(ServeDir::new(&config.web_dir))
    } else {
        api
    };

    let listener = tokio::net::TcpListener::bind(&config.bind_addr)
        .await
        .expect("failed to bind TCP listener");
    tracing::info!(
        "DUET Server v2.0 listening on http://{}",
        listener.local_addr().unwrap()
    );
    axum::serve(listener, app).await.expect("server error");
}
