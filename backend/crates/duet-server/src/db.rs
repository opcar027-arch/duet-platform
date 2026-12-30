use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserRow {
    pub id: String,
    pub email: String,
    pub display_name: String,
    pub avatar_color: String,
    pub avatar_url: String,
    pub auth_provider: String,
    pub personal_meeting_id: String,
    pub status: String,
    pub settings_json: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeetingRow {
    pub id: String,
    pub meeting_code: String,
    pub host_id: String,
    pub host_name: String,
    pub title: String,
    pub passcode_hash: Option<String>,
    pub has_passcode: bool,
    pub start_at: String,
    pub duration_min: i64,
    pub waiting_room: bool,
    pub mute_on_entry: bool,
    pub host_only_share: bool,
    pub allow_recording: bool,
    pub is_locked: bool,
    pub is_pmi: bool,
    pub status: String, // scheduled | active | ended
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContactRow {
    pub owner_id: String,
    pub contact_user_id: String,
    pub display_name: String,
    pub email: String,
    pub avatar_color: String,
    pub personal_meeting_id: String,
    pub status: String,
    pub favorite: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatChannelRow {
    pub id: String,
    pub name: String,
    pub kind: String, // channel | dm | meeting
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessageRow {
    pub id: String,
    pub channel_id: String,
    pub sender_id: String,
    pub sender_name: String,
    pub body: String,
    pub file_id: Option<String>,
    pub file_name: Option<String>,
    pub file_size: Option<i64>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordingRow {
    pub id: String,
    pub meeting_id: String,
    pub meeting_title: String,
    pub owner_id: String,
    pub owner_name: String,
    pub filename: String,
    pub mime_type: String,
    pub duration_sec: i64,
    pub size_bytes: i64,
    pub consent_count: i64,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryRow {
    pub id: String,
    pub user_id: String,
    pub meeting_id: String,
    pub meeting_code: String,
    pub title: String,
    pub role: String,
    pub joined_at: String,
    pub left_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileRow {
    pub id: String,
    pub uploader_id: String,
    pub uploader_name: String,
    pub original_name: String,
    pub mime_type: String,
    pub size_bytes: i64,
    pub sha256: String,
    pub disk_name: String,
    pub created_at: String,
}

impl Database {
    pub fn open(path: &Path) -> Result<Self, rusqlite::Error> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA temp_store = MEMORY;
            PRAGMA cache_size = -16000;
            PRAGMA busy_timeout = 5000;
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS users (
                id TEXT PRIMARY KEY,
                email TEXT UNIQUE NOT NULL,
                password_hash TEXT NOT NULL,
                display_name TEXT NOT NULL,
                avatar_color TEXT NOT NULL,
                avatar_url TEXT NOT NULL DEFAULT '',
                auth_provider TEXT NOT NULL DEFAULT 'local',
                google_sub TEXT,
                personal_meeting_id TEXT UNIQUE NOT NULL,
                status TEXT NOT NULL DEFAULT 'available',
                settings_json TEXT NOT NULL DEFAULT '{}',
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS contacts (
                owner_id TEXT NOT NULL,
                contact_user_id TEXT NOT NULL,
                favorite INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                PRIMARY KEY (owner_id, contact_user_id)
            );

            CREATE TABLE IF NOT EXISTS meetings (
                id TEXT PRIMARY KEY,
                meeting_code TEXT UNIQUE NOT NULL,
                host_id TEXT NOT NULL,
                host_name TEXT NOT NULL,
                title TEXT NOT NULL,
                passcode_hash TEXT,
                start_at TEXT NOT NULL,
                duration_min INTEGER NOT NULL DEFAULT 30,
                waiting_room INTEGER NOT NULL DEFAULT 1,
                mute_on_entry INTEGER NOT NULL DEFAULT 0,
                host_only_share INTEGER NOT NULL DEFAULT 0,
                allow_recording INTEGER NOT NULL DEFAULT 1,
                is_locked INTEGER NOT NULL DEFAULT 0,
                is_pmi INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL DEFAULT 'scheduled',
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS call_history (
                id TEXT PRIMARY KEY,
                user_id TEXT NOT NULL,
                meeting_id TEXT NOT NULL,
                meeting_code TEXT NOT NULL,
                title TEXT NOT NULL,
                role TEXT NOT NULL,
                joined_at TEXT NOT NULL,
                left_at TEXT
            );

            CREATE TABLE IF NOT EXISTS chat_channels (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                kind TEXT NOT NULL,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS chat_messages (
                id TEXT PRIMARY KEY,
                channel_id TEXT NOT NULL,
                sender_id TEXT NOT NULL,
                sender_name TEXT NOT NULL,
                body TEXT NOT NULL,
                file_id TEXT,
                file_name TEXT,
                file_size INTEGER,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS files (
                id TEXT PRIMARY KEY,
                uploader_id TEXT NOT NULL,
                uploader_name TEXT NOT NULL,
                original_name TEXT NOT NULL,
                mime_type TEXT NOT NULL,
                size_bytes INTEGER NOT NULL,
                sha256 TEXT NOT NULL,
                disk_name TEXT NOT NULL,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS recordings (
                id TEXT PRIMARY KEY,
                meeting_id TEXT NOT NULL,
                meeting_title TEXT NOT NULL,
                owner_id TEXT NOT NULL,
                owner_name TEXT NOT NULL,
                filename TEXT NOT NULL,
                mime_type TEXT NOT NULL,
                duration_sec INTEGER NOT NULL DEFAULT 0,
                size_bytes INTEGER NOT NULL DEFAULT 0,
                consent_count INTEGER NOT NULL DEFAULT 1,
                created_at TEXT NOT NULL
            );
            ",
        )?;

        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.seed_defaults()?;
        Ok(db)
    }

    fn seed_defaults(&self) -> Result<(), rusqlite::Error> {
        let now = chrono::Utc::now().to_rfc3339();
        let conn = self.conn.lock().unwrap();
        // Idempotent schema migrations for pre-existing databases
        let _ = conn.execute("ALTER TABLE users ADD COLUMN avatar_url TEXT NOT NULL DEFAULT ''", []);
        let _ = conn.execute("ALTER TABLE users ADD COLUMN auth_provider TEXT NOT NULL DEFAULT 'local'", []);
        let _ = conn.execute("ALTER TABLE users ADD COLUMN google_sub TEXT", []);
        let _ = conn.execute(
            "CREATE UNIQUE INDEX IF NOT EXISTS idx_users_google_sub ON users(google_sub) WHERE google_sub IS NOT NULL",
            [],
        );

        conn.execute(
            "INSERT OR IGNORE INTO chat_channels (id, name, kind, created_at) VALUES (?1, ?2, 'channel', ?3)",
            params!["general", "# General", now],
        )?;
        conn.execute(
            "INSERT OR IGNORE INTO chat_channels (id, name, kind, created_at) VALUES (?1, ?2, 'channel', ?3)",
            params!["engineering", "# Engineering", now],
        )?;
        conn.execute(
            "INSERT OR IGNORE INTO chat_channels (id, name, kind, created_at) VALUES (?1, ?2, 'channel', ?3)",
            params!["design", "# Design & Product", now],
        )?;
        Ok(())
    }

    fn row_to_user(r: &rusqlite::Row<'_>) -> Result<UserRow, rusqlite::Error> {
        Ok(UserRow {
            id: r.get(0)?,
            email: r.get(1)?,
            display_name: r.get(2)?,
            avatar_color: r.get(3)?,
            avatar_url: r.get(4)?,
            auth_provider: r.get(5)?,
            personal_meeting_id: r.get(6)?,
            status: r.get(7)?,
            settings_json: r.get(8)?,
            created_at: r.get(9)?,
        })
    }

    pub fn create_user(
        &self,
        id: &str,
        email: &str,
        password_hash: &str,
        display_name: &str,
        avatar_color: &str,
        pmi: &str,
        settings_json: &str,
    ) -> Result<UserRow, rusqlite::Error> {
        let now = chrono::Utc::now().to_rfc3339();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO users (id, email, password_hash, display_name, avatar_color, avatar_url, auth_provider, google_sub, personal_meeting_id, status, settings_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, '', 'local', NULL, ?6, 'available', ?7, ?8)",
            params![id, email, password_hash, display_name, avatar_color, pmi, settings_json, now],
        )?;
        Ok(UserRow {
            id: id.to_string(),
            email: email.to_string(),
            display_name: display_name.to_string(),
            avatar_color: avatar_color.to_string(),
            avatar_url: String::new(),
            auth_provider: "local".to_string(),
            personal_meeting_id: pmi.to_string(),
            status: "available".to_string(),
            settings_json: settings_json.to_string(),
            created_at: now,
        })
    }

    /// Creates a Google-backed user or links a verified Google identity onto an existing account.
    /// Never stores any Google password.
    pub fn upsert_google_user(
        &self,
        new_id: &str,
        google_sub: &str,
        email: &str,
        display_name: &str,
        avatar_color: &str,
        avatar_url: &str,
        pmi: &str,
        settings_json: &str,
    ) -> Result<(UserRow, bool), rusqlite::Error> {
        let conn = self.conn.lock().unwrap();

        // 1. Returning Google user by stable subject identifier
        let by_sub: Option<String> = conn
            .query_row(
                "SELECT id FROM users WHERE google_sub = ?1",
                params![google_sub],
                |r| r.get(0),
            )
            .optional()?;

        if let Some(existing_id) = by_sub {
            if !avatar_url.is_empty() {
                conn.execute(
                    "UPDATE users SET avatar_url = ?1 WHERE id = ?2",
                    params![avatar_url, existing_id],
                )?;
            }
            let user = conn.query_row(
                "SELECT id, email, display_name, avatar_color, avatar_url, auth_provider, personal_meeting_id, status, settings_json, created_at
                 FROM users WHERE id = ?1",
                params![existing_id],
                Self::row_to_user,
            )?;
            return Ok((user, false));
        }

        // 2. Link existing account with matching verified email
        let by_email: Option<String> = conn
            .query_row(
                "SELECT id FROM users WHERE lower(email) = lower(?1)",
                params![email],
                |r| r.get(0),
            )
            .optional()?;

        if let Some(existing_id) = by_email {
            conn.execute(
                "UPDATE users
                 SET google_sub = ?1,
                     avatar_url = CASE WHEN ?2 != '' THEN ?2 ELSE avatar_url END,
                     auth_provider = CASE WHEN auth_provider = 'local' THEN 'linked' ELSE auth_provider END
                 WHERE id = ?3",
                params![google_sub, avatar_url, existing_id],
            )?;
            let user = conn.query_row(
                "SELECT id, email, display_name, avatar_color, avatar_url, auth_provider, personal_meeting_id, status, settings_json, created_at
                 FROM users WHERE id = ?1",
                params![existing_id],
                Self::row_to_user,
            )?;
            return Ok((user, false));
        }

        // 3. Brand new user created via Google OAuth (non-Argon2 sentinel disables password login)
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO users (id, email, password_hash, display_name, avatar_color, avatar_url, auth_provider, google_sub, personal_meeting_id, status, settings_json, created_at)
             VALUES (?1, ?2, '!GOOGLE_OAUTH_NO_PASSWORD!', ?3, ?4, ?5, 'google', ?6, ?7, 'available', ?8, ?9)",
            params![new_id, email, display_name, avatar_color, avatar_url, google_sub, pmi, settings_json, now],
        )?;
        Ok((
            UserRow {
                id: new_id.to_string(),
                email: email.to_string(),
                display_name: display_name.to_string(),
                avatar_color: avatar_color.to_string(),
                avatar_url: avatar_url.to_string(),
                auth_provider: "google".to_string(),
                personal_meeting_id: pmi.to_string(),
                status: "available".to_string(),
                settings_json: settings_json.to_string(),
                created_at: now,
            },
            true,
        ))
    }

    pub fn get_user_auth_by_email(
        &self,
        email: &str,
    ) -> Result<Option<(UserRow, String)>, rusqlite::Error> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, email, display_name, avatar_color, avatar_url, auth_provider, personal_meeting_id, status, settings_json, created_at, password_hash
             FROM users WHERE lower(email) = lower(?1)",
            params![email],
            |r| Ok((Self::row_to_user(r)?, r.get(10)?)),
        )
        .optional()
    }

    pub fn get_user_by_id(&self, id: &str) -> Result<Option<UserRow>, rusqlite::Error> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, email, display_name, avatar_color, avatar_url, auth_provider, personal_meeting_id, status, settings_json, created_at
             FROM users WHERE id = ?1",
            params![id],
            Self::row_to_user,
        )
        .optional()
    }

    pub fn update_user_profile(
        &self,
        id: &str,
        display_name: Option<&str>,
        status: Option<&str>,
        avatar_color: Option<&str>,
        settings_json: Option<&str>,
    ) -> Result<Option<UserRow>, rusqlite::Error> {
        {
            let conn = self.conn.lock().unwrap();
            if let Some(dn) = display_name {
                conn.execute("UPDATE users SET display_name = ?1 WHERE id = ?2", params![dn, id])?;
            }
            if let Some(st) = status {
                conn.execute("UPDATE users SET status = ?1 WHERE id = ?2", params![st, id])?;
            }
            if let Some(ac) = avatar_color {
                conn.execute("UPDATE users SET avatar_color = ?1 WHERE id = ?2", params![ac, id])?;
            }
            if let Some(sj) = settings_json {
                conn.execute("UPDATE users SET settings_json = ?1 WHERE id = ?2", params![sj, id])?;
            }
        }
        self.get_user_by_id(id)
    }

    pub fn search_users(&self, query: &str, exclude_id: &str) -> Result<Vec<UserRow>, rusqlite::Error> {
        let pattern = format!("%{}%", query.trim());
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, email, display_name, avatar_color, avatar_url, auth_provider, personal_meeting_id, status, settings_json, created_at
             FROM users
             WHERE id != ?1 AND (lower(display_name) LIKE lower(?2) OR lower(email) LIKE lower(?2) OR personal_meeting_id LIKE ?2)
             ORDER BY display_name ASC LIMIT 30",
        )?;
        let rows = stmt.query_map(params![exclude_id, pattern], Self::row_to_user)?;
        rows.collect()
    }

    pub fn add_contact(&self, owner_id: &str, contact_user_id: &str) -> Result<(), rusqlite::Error> {
        let now = chrono::Utc::now().to_rfc3339();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO contacts (owner_id, contact_user_id, favorite, created_at) VALUES (?1, ?2, 0, ?3)",
            params![owner_id, contact_user_id, now],
        )?;
        Ok(())
    }

    pub fn remove_contact(&self, owner_id: &str, contact_user_id: &str) -> Result<(), rusqlite::Error> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM contacts WHERE owner_id = ?1 AND contact_user_id = ?2",
            params![owner_id, contact_user_id],
        )?;
        Ok(())
    }

    pub fn list_contacts(&self, owner_id: &str) -> Result<Vec<ContactRow>, rusqlite::Error> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT c.owner_id, u.id, u.display_name, u.email, u.avatar_color, u.personal_meeting_id, u.status, c.favorite
             FROM contacts c
             JOIN users u ON u.id = c.contact_user_id
             WHERE c.owner_id = ?1
             ORDER BY c.favorite DESC, u.display_name ASC",
        )?;
        let rows = stmt.query_map(params![owner_id], |r| {
            Ok(ContactRow {
                owner_id: r.get(0)?,
                contact_user_id: r.get(1)?,
                display_name: r.get(2)?,
                email: r.get(3)?,
                avatar_color: r.get(4)?,
                personal_meeting_id: r.get(5)?,
                status: r.get(6)?,
                favorite: r.get::<_, i64>(7)? != 0,
            })
        })?;
        rows.collect()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_meeting(
        &self,
        id: &str,
        meeting_code: &str,
        host_id: &str,
        host_name: &str,
        title: &str,
        passcode_hash: Option<&str>,
        start_at: &str,
        duration_min: i64,
        waiting_room: bool,
        mute_on_entry: bool,
        host_only_share: bool,
        allow_recording: bool,
        is_pmi: bool,
        status: &str,
    ) -> Result<MeetingRow, rusqlite::Error> {
        let now = chrono::Utc::now().to_rfc3339();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO meetings (id, meeting_code, host_id, host_name, title, passcode_hash, start_at, duration_min, waiting_room, mute_on_entry, host_only_share, allow_recording, is_locked, is_pmi, status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 0, ?13, ?14, ?15)",
            params![
                id,
                meeting_code,
                host_id,
                host_name,
                title,
                passcode_hash,
                start_at,
                duration_min,
                waiting_room as i64,
                mute_on_entry as i64,
                host_only_share as i64,
                allow_recording as i64,
                is_pmi as i64,
                status,
                now
            ],
        )?;
        Ok(MeetingRow {
            id: id.to_string(),
            meeting_code: meeting_code.to_string(),
            host_id: host_id.to_string(),
            host_name: host_name.to_string(),
            title: title.to_string(),
            passcode_hash: passcode_hash.map(ToOwned::to_owned),
            has_passcode: passcode_hash.is_some(),
            start_at: start_at.to_string(),
            duration_min,
            waiting_room,
            mute_on_entry,
            host_only_share,
            allow_recording,
            is_locked: false,
            is_pmi,
            status: status.to_string(),
            created_at: now,
        })
    }

    pub fn get_meeting_by_id_or_code(&self, key: &str) -> Result<Option<MeetingRow>, rusqlite::Error> {
        let normalized_digits: String = key.chars().filter(|c| c.is_ascii_digit()).collect();
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, meeting_code, host_id, host_name, title, passcode_hash, start_at, duration_min,
                    waiting_room, mute_on_entry, host_only_share, allow_recording, is_locked, is_pmi, status, created_at
             FROM meetings
             WHERE id = ?1 OR replace(meeting_code, '-', '') = ?2
             ORDER BY created_at DESC LIMIT 1",
            params![key, normalized_digits],
            Self::map_meeting_row,
        )
        .optional()
    }

    pub fn list_meetings_for_user(&self, user_id: &str) -> Result<Vec<MeetingRow>, rusqlite::Error> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, meeting_code, host_id, host_name, title, passcode_hash, start_at, duration_min,
                    waiting_room, mute_on_entry, host_only_share, allow_recording, is_locked, is_pmi, status, created_at
             FROM meetings
             WHERE host_id = ?1
             ORDER BY start_at ASC LIMIT 100",
        )?;
        let rows = stmt.query_map(params![user_id], Self::map_meeting_row)?;
        rows.collect()
    }

    pub fn update_meeting_flags(
        &self,
        meeting_id: &str,
        status: Option<&str>,
        waiting_room: Option<bool>,
        is_locked: Option<bool>,
        host_only_share: Option<bool>,
        mute_on_entry: Option<bool>,
    ) -> Result<(), rusqlite::Error> {
        let conn = self.conn.lock().unwrap();
        if let Some(s) = status {
            conn.execute("UPDATE meetings SET status = ?1 WHERE id = ?2", params![s, meeting_id])?;
        }
        if let Some(w) = waiting_room {
            conn.execute("UPDATE meetings SET waiting_room = ?1 WHERE id = ?2", params![w as i64, meeting_id])?;
        }
        if let Some(l) = is_locked {
            conn.execute("UPDATE meetings SET is_locked = ?1 WHERE id = ?2", params![l as i64, meeting_id])?;
        }
        if let Some(h) = host_only_share {
            conn.execute("UPDATE meetings SET host_only_share = ?1 WHERE id = ?2", params![h as i64, meeting_id])?;
        }
        if let Some(m) = mute_on_entry {
            conn.execute("UPDATE meetings SET mute_on_entry = ?1 WHERE id = ?2", params![m as i64, meeting_id])?;
        }
        Ok(())
    }

    pub fn delete_meeting(&self, meeting_id: &str, host_id: &str) -> Result<usize, rusqlite::Error> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM meetings WHERE id = ?1 AND host_id = ?2",
            params![meeting_id, host_id],
        )
    }

    fn map_meeting_row(r: &rusqlite::Row<'_>) -> Result<MeetingRow, rusqlite::Error> {
        let passcode_hash: Option<String> = r.get(5)?;
        Ok(MeetingRow {
            id: r.get(0)?,
            meeting_code: r.get(1)?,
            host_id: r.get(2)?,
            host_name: r.get(3)?,
            title: r.get(4)?,
            has_passcode: passcode_hash.is_some(),
            passcode_hash,
            start_at: r.get(6)?,
            duration_min: r.get(7)?,
            waiting_room: r.get::<_, i64>(8)? != 0,
            mute_on_entry: r.get::<_, i64>(9)? != 0,
            host_only_share: r.get::<_, i64>(10)? != 0,
            allow_recording: r.get::<_, i64>(11)? != 0,
            is_locked: r.get::<_, i64>(12)? != 0,
            is_pmi: r.get::<_, i64>(13)? != 0,
            status: r.get(14)?,
            created_at: r.get(15)?,
        })
    }

    pub fn record_history_join(
        &self,
        id: &str,
        user_id: &str,
        meeting_id: &str,
        meeting_code: &str,
        title: &str,
        role: &str,
    ) -> Result<(), rusqlite::Error> {
        let now = chrono::Utc::now().to_rfc3339();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO call_history (id, user_id, meeting_id, meeting_code, title, role, joined_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![id, user_id, meeting_id, meeting_code, title, role, now],
        )?;
        Ok(())
    }

    pub fn record_history_leave(&self, user_id: &str, meeting_id: &str) -> Result<(), rusqlite::Error> {
        let now = chrono::Utc::now().to_rfc3339();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE call_history SET left_at = ?1 WHERE user_id = ?2 AND meeting_id = ?3 AND left_at IS NULL",
            params![now, user_id, meeting_id],
        )?;
        Ok(())
    }

    pub fn list_history(&self, user_id: &str) -> Result<Vec<HistoryRow>, rusqlite::Error> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, user_id, meeting_id, meeting_code, title, role, joined_at, left_at
             FROM call_history WHERE user_id = ?1 ORDER BY joined_at DESC LIMIT 50",
        )?;
        let rows = stmt.query_map(params![user_id], |r| {
            Ok(HistoryRow {
                id: r.get(0)?,
                user_id: r.get(1)?,
                meeting_id: r.get(2)?,
                meeting_code: r.get(3)?,
                title: r.get(4)?,
                role: r.get(5)?,
                joined_at: r.get(6)?,
                left_at: r.get(7)?,
            })
        })?;
        rows.collect()
    }

    pub fn list_channels(&self) -> Result<Vec<ChatChannelRow>, rusqlite::Error> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, name, kind, created_at FROM chat_channels ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(ChatChannelRow {
                id: r.get(0)?,
                name: r.get(1)?,
                kind: r.get(2)?,
                created_at: r.get(3)?,
            })
        })?;
        rows.collect()
    }

    pub fn ensure_channel(&self, id: &str, name: &str, kind: &str) -> Result<(), rusqlite::Error> {
        let now = chrono::Utc::now().to_rfc3339();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO chat_channels (id, name, kind, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![id, name, kind, now],
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_chat_message(
        &self,
        id: &str,
        channel_id: &str,
        sender_id: &str,
        sender_name: &str,
        body: &str,
        file_id: Option<&str>,
        file_name: Option<&str>,
        file_size: Option<i64>,
    ) -> Result<ChatMessageRow, rusqlite::Error> {
        let now = chrono::Utc::now().to_rfc3339();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO chat_messages (id, channel_id, sender_id, sender_name, body, file_id, file_name, file_size, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![id, channel_id, sender_id, sender_name, body, file_id, file_name, file_size, now],
        )?;
        Ok(ChatMessageRow {
            id: id.to_string(),
            channel_id: channel_id.to_string(),
            sender_id: sender_id.to_string(),
            sender_name: sender_name.to_string(),
            body: body.to_string(),
            file_id: file_id.map(ToOwned::to_owned),
            file_name: file_name.map(ToOwned::to_owned),
            file_size,
            created_at: now,
        })
    }

    pub fn list_chat_messages(&self, channel_id: &str, limit: i64) -> Result<Vec<ChatMessageRow>, rusqlite::Error> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, channel_id, sender_id, sender_name, body, file_id, file_name, file_size, created_at
             FROM chat_messages WHERE channel_id = ?1 ORDER BY created_at DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![channel_id, limit], |r| {
            Ok(ChatMessageRow {
                id: r.get(0)?,
                channel_id: r.get(1)?,
                sender_id: r.get(2)?,
                sender_name: r.get(3)?,
                body: r.get(4)?,
                file_id: r.get(5)?,
                file_name: r.get(6)?,
                file_size: r.get(7)?,
                created_at: r.get(8)?,
            })
        })?;
        let mut items: Vec<ChatMessageRow> = rows.collect::<Result<_, _>>()?;
        items.reverse();
        Ok(items)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_file(
        &self,
        id: &str,
        uploader_id: &str,
        uploader_name: &str,
        original_name: &str,
        mime_type: &str,
        size_bytes: i64,
        sha256: &str,
        disk_name: &str,
    ) -> Result<FileRow, rusqlite::Error> {
        let now = chrono::Utc::now().to_rfc3339();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO files (id, uploader_id, uploader_name, original_name, mime_type, size_bytes, sha256, disk_name, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![id, uploader_id, uploader_name, original_name, mime_type, size_bytes, sha256, disk_name, now],
        )?;
        Ok(FileRow {
            id: id.to_string(),
            uploader_id: uploader_id.to_string(),
            uploader_name: uploader_name.to_string(),
            original_name: original_name.to_string(),
            mime_type: mime_type.to_string(),
            size_bytes,
            sha256: sha256.to_string(),
            disk_name: disk_name.to_string(),
            created_at: now,
        })
    }

    pub fn get_file(&self, id: &str) -> Result<Option<FileRow>, rusqlite::Error> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, uploader_id, uploader_name, original_name, mime_type, size_bytes, sha256, disk_name, created_at
             FROM files WHERE id = ?1",
            params![id],
            |r| {
                Ok(FileRow {
                    id: r.get(0)?,
                    uploader_id: r.get(1)?,
                    uploader_name: r.get(2)?,
                    original_name: r.get(3)?,
                    mime_type: r.get(4)?,
                    size_bytes: r.get(5)?,
                    sha256: r.get(6)?,
                    disk_name: r.get(7)?,
                    created_at: r.get(8)?,
                })
            },
        )
        .optional()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_recording(
        &self,
        id: &str,
        meeting_id: &str,
        meeting_title: &str,
        owner_id: &str,
        owner_name: &str,
        filename: &str,
        mime_type: &str,
        duration_sec: i64,
        size_bytes: i64,
        consent_count: i64,
    ) -> Result<RecordingRow, rusqlite::Error> {
        let now = chrono::Utc::now().to_rfc3339();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO recordings (id, meeting_id, meeting_title, owner_id, owner_name, filename, mime_type, duration_sec, size_bytes, consent_count, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![id, meeting_id, meeting_title, owner_id, owner_name, filename, mime_type, duration_sec, size_bytes, consent_count, now],
        )?;
        Ok(RecordingRow {
            id: id.to_string(),
            meeting_id: meeting_id.to_string(),
            meeting_title: meeting_title.to_string(),
            owner_id: owner_id.to_string(),
            owner_name: owner_name.to_string(),
            filename: filename.to_string(),
            mime_type: mime_type.to_string(),
            duration_sec,
            size_bytes,
            consent_count,
            created_at: now,
        })
    }

    pub fn list_recordings(&self, user_id: &str) -> Result<Vec<RecordingRow>, rusqlite::Error> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, meeting_id, meeting_title, owner_id, owner_name, filename, mime_type, duration_sec, size_bytes, consent_count, created_at
             FROM recordings WHERE owner_id = ?1 ORDER BY created_at DESC LIMIT 100",
        )?;
        let rows = stmt.query_map(params![user_id], |r| {
            Ok(RecordingRow {
                id: r.get(0)?,
                meeting_id: r.get(1)?,
                meeting_title: r.get(2)?,
                owner_id: r.get(3)?,
                owner_name: r.get(4)?,
                filename: r.get(5)?,
                mime_type: r.get(6)?,
                duration_sec: r.get(7)?,
                size_bytes: r.get(8)?,
                consent_count: r.get(9)?,
                created_at: r.get(10)?,
            })
        })?;
        rows.collect()
    }

    pub fn get_recording(&self, id: &str) -> Result<Option<RecordingRow>, rusqlite::Error> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, meeting_id, meeting_title, owner_id, owner_name, filename, mime_type, duration_sec, size_bytes, consent_count, created_at
             FROM recordings WHERE id = ?1",
            params![id],
            |r| {
                Ok(RecordingRow {
                    id: r.get(0)?,
                    meeting_id: r.get(1)?,
                    meeting_title: r.get(2)?,
                    owner_id: r.get(3)?,
                    owner_name: r.get(4)?,
                    filename: r.get(5)?,
                    mime_type: r.get(6)?,
                    duration_sec: r.get(7)?,
                    size_bytes: r.get(8)?,
                    consent_count: r.get(9)?,
                    created_at: r.get(10)?,
                })
            },
        )
        .optional()
    }

    pub fn delete_recording(&self, id: &str, owner_id: &str) -> Result<Option<RecordingRow>, rusqlite::Error> {
        let row = self.get_recording(id)?;
        if let Some(ref rec) = row {
            if rec.owner_id == owner_id {
                let conn = self.conn.lock().unwrap();
                conn.execute("DELETE FROM recordings WHERE id = ?1 AND owner_id = ?2", params![id, owner_id])?;
                return Ok(row);
            }
        }
        Ok(None)
    }
}
