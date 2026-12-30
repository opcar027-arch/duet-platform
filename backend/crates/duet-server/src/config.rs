use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::Serialize;
use sha1::Sha1;
use std::path::PathBuf;

type HmacSha1 = Hmac<Sha1>;

#[derive(Clone)]
pub struct AppConfig {
    pub bind_addr: String,
    pub db_path: PathBuf,
    pub data_dir: PathBuf,
    pub web_dir: PathBuf,
    pub jwt_secret: Vec<u8>,
    pub turn_urls: Vec<String>,
    pub turn_shared_secret: Option<String>,
    pub stun_urls: Vec<String>,
    pub public_base_url: String,
    pub google_web_client_id: Option<String>,
    pub google_client_secret: Option<String>,
    pub google_allowed_audiences: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct IceServer {
    pub urls: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credential: Option<String>,
}

impl AppConfig {
    pub fn from_env() -> Self {
        let bind_addr =
            std::env::var("DUET_BIND").unwrap_or_else(|_| "0.0.0.0:8443".to_string());
        let data_dir = PathBuf::from(
            std::env::var("DUET_DATA_DIR").unwrap_or_else(|_| "./duet-data".to_string()),
        );
        let db_path = data_dir.join("duet.db");
        let web_dir = PathBuf::from(
            std::env::var("DUET_WEB_DIR").unwrap_or_else(|_| "../web".to_string()),
        );

        let jwt_secret = match std::env::var("DUET_JWT_SECRET") {
            Ok(s) if s.len() >= 16 => s.into_bytes(),
            _ => {
                let secret_path = data_dir.join(".jwt_secret");
                if let Ok(bytes) = std::fs::read(&secret_path) {
                    if bytes.len() >= 32 {
                        bytes
                    } else {
                        Self::init_secret(&data_dir, &secret_path)
                    }
                } else {
                    Self::init_secret(&data_dir, &secret_path)
                }
            }
        };

        let stun_urls = std::env::var("DUET_STUN_URLS")
            .map(|v| {
                v.split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_else(|_| vec!["stun:stun.l.google.com:19302".to_string()]);

        let turn_urls = std::env::var("DUET_TURN_URLS")
            .map(|v| {
                v.split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        let turn_shared_secret = std::env::var("DUET_TURN_SECRET")
            .ok()
            .filter(|s| !s.is_empty());

        let public_base_url = std::env::var("DUET_PUBLIC_URL")
            .unwrap_or_else(|_| format!("http://127.0.0.1:{}", bind_addr.split(':').last().unwrap_or("8443")));

        let google_web_client_id = std::env::var("DUET_GOOGLE_CLIENT_ID")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let google_client_secret = std::env::var("DUET_GOOGLE_CLIENT_SECRET")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let mut google_allowed_audiences: Vec<String> = Vec::new();
        if let Some(ref cid) = google_web_client_id {
            google_allowed_audiences.push(cid.clone());
        }
        if let Ok(extra) = std::env::var("DUET_GOOGLE_ANDROID_CLIENT_ID") {
            let trimmed = extra.trim().to_string();
            if !trimmed.is_empty() && !google_allowed_audiences.contains(&trimmed) {
                google_allowed_audiences.push(trimmed);
            }
        }
        if let Ok(csv) = std::env::var("DUET_GOOGLE_ALLOWED_AUDIENCES") {
            for item in csv.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
                if !google_allowed_audiences.contains(&item) {
                    google_allowed_audiences.push(item);
                }
            }
        }

        Self {
            bind_addr,
            db_path,
            data_dir,
            web_dir,
            jwt_secret,
            turn_urls,
            turn_shared_secret,
            stun_urls,
            public_base_url,
            google_web_client_id,
            google_client_secret,
            google_allowed_audiences,
        }
    }

    fn init_secret(data_dir: &PathBuf, secret_path: &PathBuf) -> Vec<u8> {
        let _ = std::fs::create_dir_all(data_dir);
        let mut buf = vec![0u8; 32];
        rand::thread_rng().fill_bytes(&mut buf);
        let _ = std::fs::write(secret_path, &buf);
        buf
    }

    /// Generates time-limited RFC 5766 TURN REST credentials without exposing shared secrets.
    pub fn ice_servers_for_user(&self, user_id: &str) -> Vec<IceServer> {
        let mut servers = Vec::new();
        if !self.stun_urls.is_empty() {
            servers.push(IceServer {
                urls: self.stun_urls.clone(),
                username: None,
                credential: None,
            });
        }
        if !self.turn_urls.is_empty() {
            if let Some(secret) = &self.turn_shared_secret {
                let expiry = chrono::Utc::now().timestamp() + 3600;
                let username = format!("{expiry}:{user_id}");
                let mut mac = HmacSha1::new_from_slice(secret.as_bytes())
                    .expect("HMAC accepts any key length");
                mac.update(username.as_bytes());
                let credential = BASE64.encode(mac.finalize().into_bytes());
                servers.push(IceServer {
                    urls: self.turn_urls.clone(),
                    username: Some(username),
                    credential: Some(credential),
                });
            }
        }
        servers
    }
}
