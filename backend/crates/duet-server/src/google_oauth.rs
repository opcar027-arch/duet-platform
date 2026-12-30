use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use dashmap::DashMap;
use rand::RngCore;
use rsa::pkcs1v15::{Signature, VerifyingKey};
use rsa::signature::Verifier;
use rsa::{BigUint, RsaPublicKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;

pub const GOOGLE_JWKS_URL: &str = "https://www.googleapis.com/oauth2/v3/certs";
pub const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
pub const GOOGLE_AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoogleClaims {
    pub sub: String,
    pub email: String,
    pub email_verified: bool,
    pub name: String,
    pub picture: String,
    pub aud: String,
    pub iss: String,
    pub exp: i64,
    pub nonce: Option<String>,
}

#[derive(Debug, Clone)]
pub enum GoogleAuthError {
    NotConfigured(&'static str),
    ProviderUnavailable(String),
    InvalidToken(String),
    ExpiredToken,
    UnverifiedEmail,
}

impl GoogleAuthError {
    pub fn status_and_message(&self) -> (axum::http::StatusCode, String) {
        use axum::http::StatusCode;
        match self {
            Self::NotConfigured(msg) => (StatusCode::SERVICE_UNAVAILABLE, (*msg).to_string()),
            Self::ProviderUnavailable(msg) => (StatusCode::SERVICE_UNAVAILABLE, msg.clone()),
            Self::InvalidToken(msg) => (StatusCode::UNAUTHORIZED, msg.clone()),
            Self::ExpiredToken => (
                StatusCode::UNAUTHORIZED,
                "Google ID token has expired. Please sign in again.".to_string(),
            ),
            Self::UnverifiedEmail => (
                StatusCode::FORBIDDEN,
                "Google account email address must be verified.".to_string(),
            ),
        }
    }
}

#[derive(Debug, Deserialize)]
struct JwtHeader {
    alg: String,
    kid: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawGooglePayload {
    iss: Option<String>,
    aud: Option<String>,
    sub: Option<String>,
    email: Option<String>,
    email_verified: Option<bool>,
    name: Option<String>,
    picture: Option<String>,
    nonce: Option<String>,
    exp: Option<i64>,
    iat: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct JwksResponse {
    keys: Vec<JwkEntry>,
}

#[derive(Debug, Deserialize)]
struct JwkEntry {
    kty: String,
    kid: Option<String>,
    alg: Option<String>,
    n: Option<String>,
    e: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TokenExchangeResponse {
    id_token: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

#[derive(Default)]
struct CachedJwks {
    keys: HashMap<String, RsaPublicKey>,
    expires_at: Option<Instant>,
    last_fetch: Option<Instant>,
}

#[derive(Debug, Clone)]
pub struct PendingOAuthState {
    pub code_verifier: String,
    pub nonce: String,
    pub redirect_origin: String,
    pub created_at: Instant,
}

pub struct GoogleOAuthService {
    http: reqwest::Client,
    jwks_url: String,
    token_url: String,
    jwks_cache: RwLock<CachedJwks>,
    pub pending_states: DashMap<String, PendingOAuthState>,
}

impl GoogleOAuthService {
    pub fn new() -> Self {
        Self::with_urls(GOOGLE_JWKS_URL.to_string(), GOOGLE_TOKEN_URL.to_string())
    }

    pub fn with_urls(jwks_url: String, token_url: String) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(8))
            .user_agent("DUET-Server/2.0")
            .build()
            .expect("reqwest client init");
        Self {
            http,
            jwks_url,
            token_url,
            jwks_cache: RwLock::new(CachedJwks::default()),
            pending_states: DashMap::new(),
        }
    }

    fn random_b64(len: usize) -> String {
        let mut buf = vec![0u8; len];
        rand::thread_rng().fill_bytes(&mut buf);
        URL_SAFE_NO_PAD.encode(buf)
    }

    pub fn start_pkce_flow(
        &self,
        client_id: &str,
        redirect_uri: &str,
        redirect_origin: &str,
    ) -> String {
        let now = Instant::now();
        self.pending_states
            .retain(|_, v| now.duration_since(v.created_at) < Duration::from_secs(600));

        let state = Self::random_b64(24);
        let code_verifier = Self::random_b64(32);
        let nonce = Self::random_b64(16);

        let challenge_hash = Sha256::digest(code_verifier.as_bytes());
        let code_challenge = URL_SAFE_NO_PAD.encode(challenge_hash);

        self.pending_states.insert(
            state.clone(),
            PendingOAuthState {
                code_verifier,
                nonce: nonce.clone(),
                redirect_origin: redirect_origin.to_string(),
                created_at: now,
            },
        );

        let mut url = reqwest::Url::parse(GOOGLE_AUTH_URL).expect("valid Google auth URL");
        url.query_pairs_mut()
            .append_pair("client_id", client_id)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("response_type", "code")
            .append_pair("scope", "openid email profile")
            .append_pair("state", &state)
            .append_pair("nonce", &nonce)
            .append_pair("code_challenge", &code_challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("prompt", "select_account");
        url.to_string()
    }

    pub async fn exchange_code_and_verify(
        &self,
        code: &str,
        state_param: &str,
        redirect_uri: &str,
        client_id: &str,
        client_secret: &str,
        allowed_audiences: &[String],
    ) -> Result<(GoogleClaims, String), GoogleAuthError> {
        let Some((_, pending)) = self.pending_states.remove(state_param) else {
            return Err(GoogleAuthError::InvalidToken(
                "OAuth state missing or expired. Please try again.".to_string(),
            ));
        };
        if pending.created_at.elapsed() > Duration::from_secs(600) {
            return Err(GoogleAuthError::ExpiredToken);
        }

        let resp = self
            .http
            .post(&self.token_url)
            .form(&[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("code_verifier", pending.code_verifier.as_str()),
                ("redirect_uri", redirect_uri),
                ("client_id", client_id),
                ("client_secret", client_secret),
            ])
            .send()
            .await
            .map_err(|e| {
                GoogleAuthError::ProviderUnavailable(format!(
                    "Unable to reach Google OAuth token endpoint: {e}"
                ))
            })?;

        let status = resp.status();
        let body: TokenExchangeResponse = resp.json().await.map_err(|e| {
            GoogleAuthError::ProviderUnavailable(format!("Invalid Google token response: {e}"))
        })?;

        if !status.is_success() {
            let detail = body
                .error_description
                .or(body.error)
                .unwrap_or_else(|| format!("HTTP {status}"));
            return Err(GoogleAuthError::InvalidToken(format!(
                "Google OAuth code exchange failed: {detail}"
            )));
        }

        let Some(id_token) = body.id_token else {
            return Err(GoogleAuthError::InvalidToken(
                "Google token response did not include an id_token".to_string(),
            ));
        };

        let claims = self
            .verify_id_token(&id_token, allowed_audiences, Some(&pending.nonce), None)
            .await?;
        Ok((claims, pending.redirect_origin))
    }

    async fn get_rsa_key(
        &self,
        kid: Option<&str>,
    ) -> Result<RsaPublicKey, GoogleAuthError> {
        let now = Instant::now();
        {
            let cache = self.jwks_cache.read().await;
            let valid = cache.expires_at.is_some_and(|exp| now < exp);
            if valid {
                if let Some(k) = kid {
                    if let Some(pk) = cache.keys.get(k) {
                        return Ok(pk.clone());
                    }
                } else if cache.keys.len() == 1 {
                    if let Some(pk) = cache.keys.values().next() {
                        return Ok(pk.clone());
                    }
                }
            }
        }

        // Refresh JWKS (rate-limited to avoid hammering Google on invalid kids)
        let should_fetch = {
            let cache = self.jwks_cache.read().await;
            let valid = cache.expires_at.is_some_and(|exp| now < exp);
            let cooling_down = cache
                .last_fetch
                .is_some_and(|lf| now.duration_since(lf) < Duration::from_secs(5));
            !valid || !cooling_down
        };

        if should_fetch {
            self.refresh_jwks().await?;
        }

        let cache = self.jwks_cache.read().await;
        if let Some(k) = kid {
            cache.keys.get(k).cloned().ok_or_else(|| {
                GoogleAuthError::InvalidToken("Unknown Google signing key (kid)".to_string())
            })
        } else if cache.keys.len() == 1 {
            cache
                .keys
                .values()
                .next()
                .cloned()
                .ok_or_else(|| GoogleAuthError::InvalidToken("No matching JWKS key".to_string()))
        } else {
            Err(GoogleAuthError::InvalidToken(
                "Missing kid in Google ID token header".to_string(),
            ))
        }
    }

    async fn refresh_jwks(&self) -> Result<(), GoogleAuthError> {
        let resp = self.http.get(&self.jwks_url).send().await.map_err(|e| {
            GoogleAuthError::ProviderUnavailable(format!(
                "Cannot reach Google OIDC certificates endpoint (offline or network error): {e}"
            ))
        })?;
        if !resp.status().is_success() {
            return Err(GoogleAuthError::ProviderUnavailable(format!(
                "Google JWKS endpoint returned HTTP {}",
                resp.status()
            )));
        }

        let max_age_secs = resp
            .headers()
            .get(reqwest::header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok())
            .and_then(|cc| {
                cc.split(',').find_map(|part| {
                    part.trim()
                        .strip_prefix("max-age=")
                        .and_then(|n| n.parse::<u64>().ok())
                })
            })
            .unwrap_or(3600)
            .clamp(60, 86400);

        let jwks: JwksResponse = resp.json().await.map_err(|e| {
            GoogleAuthError::ProviderUnavailable(format!("Malformed Google JWKS payload: {e}"))
        })?;

        let mut new_keys = HashMap::new();
        for entry in jwks.keys {
            if entry.kty != "RSA" {
                continue;
            }
            if let Some(ref alg) = entry.alg {
                if alg != "RS256" {
                    continue;
                }
            }
            let (Some(kid), Some(n_b64), Some(e_b64)) = (entry.kid, entry.n, entry.e) else {
                continue;
            };
            if let (Ok(n_bytes), Ok(e_bytes)) =
                (URL_SAFE_NO_PAD.decode(n_b64), URL_SAFE_NO_PAD.decode(e_b64))
            {
                let n = BigUint::from_bytes_be(&n_bytes);
                let e = BigUint::from_bytes_be(&e_bytes);
                if let Ok(pk) = RsaPublicKey::new(n, e) {
                    new_keys.insert(kid, pk);
                }
            }
        }

        if new_keys.is_empty() {
            return Err(GoogleAuthError::ProviderUnavailable(
                "Google JWKS returned zero valid RS256 keys".to_string(),
            ));
        }

        let now = Instant::now();
        let mut cache = self.jwks_cache.write().await;
        cache.keys = new_keys;
        cache.last_fetch = Some(now);
        cache.expires_at = Some(now + Duration::from_secs(max_age_secs));
        Ok(())
    }

    pub async fn verify_id_token(
        &self,
        id_token: &str,
        allowed_audiences: &[String],
        expected_nonce: Option<&str>,
        now_override: Option<i64>,
    ) -> Result<GoogleClaims, GoogleAuthError> {
        if allowed_audiences.is_empty() {
            return Err(GoogleAuthError::NotConfigured(
                "Google OAuth is not configured on the server (set DUET_GOOGLE_CLIENT_ID).",
            ));
        }

        let mut parts = id_token.trim().split('.');
        let (Some(h_b64), Some(p_b64), Some(s_b64), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(GoogleAuthError::InvalidToken(
                "Malformed Google ID token".to_string(),
            ));
        };

        let header_bytes = URL_SAFE_NO_PAD.decode(h_b64).map_err(|_| {
            GoogleAuthError::InvalidToken("Invalid Google ID token header encoding".to_string())
        })?;
        let header: JwtHeader = serde_json::from_slice(&header_bytes).map_err(|_| {
            GoogleAuthError::InvalidToken("Invalid Google ID token header JSON".to_string())
        })?;
        if header.alg != "RS256" {
            return Err(GoogleAuthError::InvalidToken(format!(
                "Unsupported JWT signing algorithm: {}",
                header.alg
            )));
        }

        let pub_key = self.get_rsa_key(header.kid.as_deref()).await?;

        let sig_bytes = URL_SAFE_NO_PAD.decode(s_b64).map_err(|_| {
            GoogleAuthError::InvalidToken("Invalid Google ID token signature encoding".to_string())
        })?;
        let signature = Signature::try_from(sig_bytes.as_slice()).map_err(|_| {
            GoogleAuthError::InvalidToken("Malformed RSA signature".to_string())
        })?;

        let signing_input = format!("{h_b64}.{p_b64}");
        let verifying_key = VerifyingKey::<Sha256>::new(pub_key);
        verifying_key
            .verify(signing_input.as_bytes(), &signature)
            .map_err(|_| {
                GoogleAuthError::InvalidToken("Invalid Google ID token signature".to_string())
            })?;

        let payload_bytes = URL_SAFE_NO_PAD.decode(p_b64).map_err(|_| {
            GoogleAuthError::InvalidToken("Invalid Google ID token payload encoding".to_string())
        })?;
        let payload: RawGooglePayload = serde_json::from_slice(&payload_bytes).map_err(|_| {
            GoogleAuthError::InvalidToken("Invalid Google ID token claims JSON".to_string())
        })?;

        let iss = payload.iss.unwrap_or_default();
        if iss != "https://accounts.google.com" && iss != "accounts.google.com" {
            return Err(GoogleAuthError::InvalidToken(format!(
                "Invalid Google token issuer: {iss}"
            )));
        }

        let aud = payload.aud.unwrap_or_default();
        if !allowed_audiences.iter().any(|a| a == &aud) {
            return Err(GoogleAuthError::InvalidToken(
                "Google token audience does not match DUET OAuth Client ID".to_string(),
            ));
        }

        let now = now_override.unwrap_or_else(|| chrono::Utc::now().timestamp());
        let exp = payload.exp.ok_or_else(|| {
            GoogleAuthError::InvalidToken("Missing exp claim in Google ID token".to_string())
        })?;
        if now > exp + 30 {
            return Err(GoogleAuthError::ExpiredToken);
        }
        if let Some(iat) = payload.iat {
            if iat > now + 300 {
                return Err(GoogleAuthError::InvalidToken(
                    "Google ID token issued in the future".to_string(),
                ));
            }
        }

        if let Some(exp_nonce) = expected_nonce {
            if payload.nonce.as_deref() != Some(exp_nonce) {
                return Err(GoogleAuthError::InvalidToken(
                    "Google ID token nonce mismatch".to_string(),
                ));
            }
        }

        let sub = payload.sub.filter(|s| !s.trim().is_empty()).ok_or_else(|| {
            GoogleAuthError::InvalidToken("Missing sub claim in Google ID token".to_string())
        })?;
        let email = payload
            .email
            .map(|e| e.trim().to_lowercase())
            .filter(|e| !e.is_empty() && e.contains('@'))
            .ok_or_else(|| {
                GoogleAuthError::InvalidToken("Missing email claim in Google ID token".to_string())
            })?;
        if payload.email_verified != Some(true) {
            return Err(GoogleAuthError::UnverifiedEmail);
        }

        let name = payload
            .name
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| email.split('@').next().unwrap_or("DUET User").to_string());

        let picture = payload
            .picture
            .map(|p| p.trim().to_string())
            .filter(|p| p.starts_with("https://"))
            .unwrap_or_default();

        Ok(GoogleClaims {
            sub,
            email,
            email_verified: true,
            name,
            picture,
            aud,
            iss,
            exp,
            nonce: payload.nonce,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::get, Json, Router};
    use rand::rngs::OsRng;
    use rsa::pkcs1v15::SigningKey;
    use rsa::signature::{SignatureEncoding, Signer};
    use rsa::traits::PublicKeyParts;
    use rsa::RsaPrivateKey;

    fn sign_test_jwt(
        priv_key: &RsaPrivateKey,
        kid: &str,
        payload: serde_json::Value,
    ) -> String {
        let header = serde_json::json!({ "alg": "RS256", "typ": "JWT", "kid": kid });
        let h = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header).unwrap());
        let p = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&payload).unwrap());
        let input = format!("{h}.{p}");
        let signing_key = SigningKey::<Sha256>::new(priv_key.clone());
        let sig = signing_key.sign(input.as_bytes());
        let s = URL_SAFE_NO_PAD.encode(sig.to_bytes());
        format!("{input}.{s}")
    }

    async fn spawn_test_jwks(pub_key: &RsaPublicKey, kid: &str) -> String {
        let n_b64 = URL_SAFE_NO_PAD.encode(pub_key.n().to_bytes_be());
        let e_b64 = URL_SAFE_NO_PAD.encode(pub_key.e().to_bytes_be());
        let jwks = serde_json::json!({
            "keys": [{
                "kty": "RSA",
                "alg": "RS256",
                "use": "sig",
                "kid": kid,
                "n": n_b64,
                "e": e_b64
            }]
        });
        let app = Router::new().route("/certs", get(move || async move { Json(jwks.clone()) }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{addr}/certs")
    }

    #[tokio::test]
    async fn google_oidc_verification_covers_valid_invalid_expired_and_offline() {
        let priv_key = RsaPrivateKey::new(&mut OsRng, 2048).unwrap();
        let pub_key = priv_key.to_public_key();
        let kid = "test-key-1";
        let jwks_url = spawn_test_jwks(&pub_key, kid).await;
        let svc = GoogleOAuthService::with_urls(jwks_url, GOOGLE_TOKEN_URL.to_string());
        let aud = vec!["12345-test.apps.googleusercontent.com".to_string()];
        let now = chrono::Utc::now().timestamp();

        // 1. Valid ID token
        let valid_jwt = sign_test_jwt(
            &priv_key,
            kid,
            serde_json::json!({
                "iss": "https://accounts.google.com",
                "aud": "12345-test.apps.googleusercontent.com",
                "sub": "google-sub-001",
                "email": "Alice.OAuth@Example.com",
                "email_verified": true,
                "name": "Alice OAuth",
                "picture": "https://lh3.googleusercontent.com/a/example",
                "nonce": "n-123",
                "iat": now - 10,
                "exp": now + 3600
            }),
        );
        let claims = svc
            .verify_id_token(&valid_jwt, &aud, Some("n-123"), Some(now))
            .await
            .expect("valid Google token");
        assert_eq!(claims.sub, "google-sub-001");
        assert_eq!(claims.email, "alice.oauth@example.com");
        assert_eq!(claims.name, "Alice OAuth");
        assert_eq!(claims.picture, "https://lh3.googleusercontent.com/a/example");

        // 2. Tampered token (invalid signature)
        let mut tampered = valid_jwt.clone();
        tampered.pop();
        tampered.push(if valid_jwt.ends_with('A') { 'B' } else { 'A' });
        assert!(matches!(
            svc.verify_id_token(&tampered, &aud, None, Some(now)).await,
            Err(GoogleAuthError::InvalidToken(_))
        ));

        // 3. Wrong audience
        let wrong_aud = sign_test_jwt(
            &priv_key,
            kid,
            serde_json::json!({
                "iss": "https://accounts.google.com",
                "aud": "other-client.apps.googleusercontent.com",
                "sub": "google-sub-001",
                "email": "alice@example.com",
                "email_verified": true,
                "exp": now + 3600
            }),
        );
        assert!(matches!(
            svc.verify_id_token(&wrong_aud, &aud, None, Some(now)).await,
            Err(GoogleAuthError::InvalidToken(_))
        ));

        // 4. Wrong issuer
        let wrong_iss = sign_test_jwt(
            &priv_key,
            kid,
            serde_json::json!({
                "iss": "https://evil.example.com",
                "aud": "12345-test.apps.googleusercontent.com",
                "sub": "google-sub-001",
                "email": "alice@example.com",
                "email_verified": true,
                "exp": now + 3600
            }),
        );
        assert!(matches!(
            svc.verify_id_token(&wrong_iss, &aud, None, Some(now)).await,
            Err(GoogleAuthError::InvalidToken(_))
        ));

        // 5. Expired token
        let expired = sign_test_jwt(
            &priv_key,
            kid,
            serde_json::json!({
                "iss": "https://accounts.google.com",
                "aud": "12345-test.apps.googleusercontent.com",
                "sub": "google-sub-001",
                "email": "alice@example.com",
                "email_verified": true,
                "exp": now - 120
            }),
        );
        assert!(matches!(
            svc.verify_id_token(&expired, &aud, None, Some(now)).await,
            Err(GoogleAuthError::ExpiredToken)
        ));

        // 6. Unverified email rejected
        let unverified = sign_test_jwt(
            &priv_key,
            kid,
            serde_json::json!({
                "iss": "https://accounts.google.com",
                "aud": "12345-test.apps.googleusercontent.com",
                "sub": "google-sub-001",
                "email": "alice@example.com",
                "email_verified": false,
                "exp": now + 3600
            }),
        );
        assert!(matches!(
            svc.verify_id_token(&unverified, &aud, None, Some(now)).await,
            Err(GoogleAuthError::UnverifiedEmail)
        ));

        // 7. Offline / unreachable JWKS fails closed with ProviderUnavailable
        let offline_svc = GoogleOAuthService::with_urls(
            "http://127.0.0.1:9/unreachable-certs".to_string(),
            GOOGLE_TOKEN_URL.to_string(),
        );
        assert!(matches!(
            offline_svc.verify_id_token(&valid_jwt, &aud, None, Some(now)).await,
            Err(GoogleAuthError::ProviderUnavailable(_))
        ));
    }
}
