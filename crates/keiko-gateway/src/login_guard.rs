//! Pengaman login: pembatasan percobaan per akun dan per IP, serta kebijakan password.
//!
//! Percobaan dipesan sebelum password diverifikasi, jadi tebakan paralel tidak bisa
//! melewati batas. Hitungan disimpan di Postgres sehingga berlaku lintas replika dan
//! bertahan saat gateway dimulai ulang. Email yang tidak terdaftar diperlakukan sama
//! agar respons tidak membocorkan akun mana yang ada.

use axum::http::{HeaderMap, StatusCode};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::net::{IpAddr, SocketAddr};
use uuid::Uuid;

use crate::auth::ApiError;
use crate::config::Config;
use crate::crypto::verify_password_blocking;
use crate::state::Settings;

/// Batas per IP adalah kelipatan batas per akun, karena satu kantor bisa berbagi satu IP.
const IP_FACTOR: i32 = 10;
const MAX_PASSWORD_BYTES: usize = 256;
const COMMON: &[&str] = &[
    "password", "passw", "pass", "passwordpassword", "qwerty", "qwertyuiop", "qwertyuiopasdf", "admin", "administrator", "welcome", "letmein", "changeme", "iloveyou", "monkey", "dragon", "football",
    "baseball", "sunshine", "princess", "master", "secret", "rahasia", "katasandi", "indonesia", "bismillah", "sayang", "ninerouter", "keiko", "gateway",
];

/// Satu percobaan login yang sudah dihitung.
pub struct Attempt {
    key: String,
    failures: i32,
    max: i32,
    lock_minutes: i32,
}

pub fn email_key(email: &str) -> String {
    format!("email:{email}")
}

pub fn change_key(user: Uuid) -> String {
    format!("change:{user}")
}

/// Kunci IP. IPv6 digabung per /64 karena satu klien biasanya menguasai seluruh blok itu.
pub fn ip_key(ip: &IpAddr) -> String {
    match ip.to_canonical() {
        IpAddr::V4(v4) => format!("ip:{v4}"),
        IpAddr::V6(v6) => {
            let s = v6.segments();
            format!("ip:{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
        }
    }
}

fn locked(secs: i64) -> ApiError {
    let mut e = ApiError::new(StatusCode::TOO_MANY_REQUESTS, "terlalu banyak percobaan gagal; coba lagi nanti").with_code("locked");
    e.retry_after = Some(secs.max(1));
    e
}

impl Attempt {
    pub async fn account(db: &PgPool, st: &Settings, key: String) -> Result<Attempt, ApiError> {
        Self::reserve(db, key, st.login_max_attempts, st.login_lockout_minutes).await
    }

    pub async fn ip(db: &PgPool, st: &Settings, ip: &IpAddr) -> Result<Attempt, ApiError> {
        Self::reserve(db, ip_key(ip), st.login_max_attempts * IP_FACTOR, st.login_lockout_minutes).await
    }

    async fn reserve(db: &PgPool, key: String, max: i32, lock_minutes: i32) -> Result<Attempt, ApiError> {
        let row: Option<(i32,)> = sqlx::query_as(
            "INSERT INTO login_throttle AS t (key, failures) VALUES ($1, 1)
             ON CONFLICT (key) DO UPDATE SET
                failures = CASE WHEN t.locked_until IS NOT NULL OR t.window_start < now() - make_interval(mins => $2) THEN 1 ELSE t.failures + 1 END,
                window_start = CASE WHEN t.locked_until IS NOT NULL OR t.window_start < now() - make_interval(mins => $2) THEN now() ELSE t.window_start END,
                locked_until = NULL
             WHERE t.locked_until IS NULL OR t.locked_until <= now()
             RETURNING failures",
        )
        .bind(&key)
        .bind(lock_minutes)
        .fetch_optional(db)
        .await?;
        match row {
            Some((failures,)) if failures <= max => Ok(Attempt { key, failures, max, lock_minutes }),
            Some(_) => Err(locked(lock_minutes as i64 * 60)),
            None => {
                let left: Option<(i64,)> = sqlx::query_as("SELECT ceil(extract(epoch FROM locked_until - now()))::bigint FROM login_throttle WHERE key = $1 AND locked_until IS NOT NULL").bind(&key).fetch_optional(db).await?;
                Err(locked(left.map(|l| l.0).unwrap_or(1)))
            }
        }
    }

    /// Percobaan gagal. Mengembalikan `true` bila percobaan ini mengunci kuncinya.
    pub async fn fail(&self, db: &PgPool) -> Result<bool, ApiError> {
        if self.failures < self.max {
            return Ok(false);
        }
        let r = sqlx::query("UPDATE login_throttle SET locked_until = now() + make_interval(mins => $2) WHERE key = $1 AND locked_until IS NULL").bind(&self.key).bind(self.lock_minutes).execute(db).await?;
        Ok(r.rows_affected() > 0)
    }

    /// Kembalikan jatah percobaan ini tanpa menghapus kegagalan sebelumnya.
    pub async fn release(&self, db: &PgPool) -> Result<(), ApiError> {
        sqlx::query("UPDATE login_throttle SET failures = GREATEST(failures - 1, 0) WHERE key = $1").bind(&self.key).execute(db).await?;
        Ok(())
    }

    pub async fn clear(&self, db: &PgPool) -> Result<(), ApiError> {
        clear(db, &self.key).await
    }
}

pub async fn clear(db: &PgPool, key: &str) -> Result<(), ApiError> {
    sqlx::query("DELETE FROM login_throttle WHERE key = $1").bind(key).execute(db).await?;
    Ok(())
}

pub async fn purge(db: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM login_throttle WHERE window_start < now() - interval '2 days' AND (locked_until IS NULL OR locked_until < now())").execute(db).await?;
    Ok(())
}

/// IP klien untuk pembatasan dan audit. `X-Forwarded-For` hanya dipercaya dari loopback
/// atau dari dashboard yang membawa `KEIKO_PROXY_SECRET`; yang diambil entri terakhir,
/// yaitu yang ditambahkan proxy terdekat.
///
/// `None` berarti IP pengguna tidak diketahui: dashboard membawa secret tetapi tidak
/// mengirim `X-Forwarded-For`, karena tidak ada reverse proxy tepercaya di depannya
/// (`KEIKO_TRUST_PROXY` tidak diset). IP koneksi saat itu milik dashboard, bukan pengguna,
/// jadi tidak dipakai untuk batas per IP maupun audit.
pub fn client_ip(cfg: &Config, headers: &HeaderMap, peer: &SocketAddr) -> Option<IpAddr> {
    let sent = headers.get("x-keiko-proxy-secret").map(|v| Sha256::digest(v.as_bytes()));
    let by_secret = cfg.proxy_secret.as_deref().is_some_and(|s| sent == Some(Sha256::digest(s.as_bytes())));
    if by_secret || peer.ip().is_loopback() {
        if let Some(ip) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()).and_then(|v| v.rsplit(',').next()).and_then(|v| v.trim().parse::<IpAddr>().ok()) {
            return Some(ip.to_canonical());
        }
    }
    if by_secret {
        return None;
    }
    Some(peer.ip().to_canonical())
}

/// Cek kebijakan password yang tidak butuh database.
pub fn check_policy(st: &Settings, email: &str, pw: &str) -> Result<(), ApiError> {
    if pw.chars().count() < st.password_min_length as usize {
        return Err(ApiError::bad(format!("password minimal {} karakter", st.password_min_length)).with_code("password_too_short"));
    }
    if pw.len() > MAX_PASSWORD_BYTES {
        return Err(ApiError::bad(format!("password maksimal {MAX_PASSWORD_BYTES} byte")).with_code("password_too_long"));
    }
    let lower = pw.to_lowercase();
    let letters: String = lower.chars().filter(|c| c.is_alphabetic()).collect();
    let distinct = lower.chars().collect::<std::collections::HashSet<_>>().len();
    if letters.is_empty() || distinct < 5 || COMMON.contains(&letters.as_str()) {
        return Err(ApiError::bad("password terlalu mudah ditebak").with_code("password_common"));
    }
    let local = email.split('@').next().unwrap_or("").to_lowercase();
    if local.chars().count() >= 4 && lower.contains(&local) {
        return Err(ApiError::bad("password tidak boleh memuat alamat email").with_code("password_has_email"));
    }
    Ok(())
}

/// Ganti password: tolak pemakaian ulang, simpan hash lama ke riwayat.
pub async fn set_password(db: &PgPool, st: &Settings, user: Uuid, old_hash: Option<&str>, new_hash: String, new_plain: &str) -> Result<(), ApiError> {
    let past: Vec<(String,)> = sqlx::query_as("SELECT password_hash FROM password_history WHERE user_id = $1 ORDER BY created_at DESC LIMIT $2").bind(user).bind(st.password_history as i64).fetch_all(db).await?;
    for h in old_hash.into_iter().map(str::to_string).chain(past.into_iter().map(|p| p.0)) {
        if verify_password_blocking(new_plain, &h).await {
            return Err(ApiError::bad("password ini sudah pernah dipakai").with_code("password_reused"));
        }
    }
    let mut tx = db.begin().await?;
    if let Some(h) = old_hash {
        sqlx::query("INSERT INTO password_history (id, user_id, password_hash) VALUES ($1, $2, $3)").bind(Uuid::new_v4()).bind(user).bind(h).execute(&mut *tx).await?;
    }
    sqlx::query("DELETE FROM password_history WHERE user_id = $1 AND id NOT IN (SELECT id FROM password_history WHERE user_id = $1 ORDER BY created_at DESC LIMIT 24)").bind(user).execute(&mut *tx).await?;
    sqlx::query("UPDATE users SET password_hash = $2, must_change_password = false WHERE id = $1").bind(user).bind(new_hash).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_rejects_weak_passwords() {
        let st = Settings::default();
        let code = |pw: &str| check_policy(&st, "budi.santoso@kantor.id", pw).err().and_then(|e| e.code);
        assert_eq!(code("pendek-1"), Some("password_too_short"));
        assert_eq!(code("Password123!"), Some("password_common"));
        assert_eq!(code("839201748392"), Some("password_common"));
        assert_eq!(code("abababababab"), Some("password_common"));
        assert_eq!(code("Budi.Santoso-2026"), Some("password_has_email"));
        assert_eq!(code(&"kuda-laut-".repeat(40)), Some("password_too_long"));
        assert_eq!(code("kuda laut biru 7"), None);
    }

    #[test]
    fn forwarded_ip_needs_a_trusted_hop() {
        let mut cfg = Config::for_tests("postgres://x");
        cfg.proxy_secret = Some("rahasia-proxy".into());
        let peer: SocketAddr = "172.20.0.5:4000".parse().unwrap();
        let ip = |h: &HeaderMap, p: &SocketAddr| client_ip(&cfg, h, p).map(|i| i.to_string());
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-for", "1.1.1.1, 203.0.113.9".parse().unwrap());
        assert_eq!(ip(&h, &peer).as_deref(), Some("172.20.0.5"));
        h.insert("x-keiko-proxy-secret", "salah".parse().unwrap());
        assert_eq!(ip(&h, &peer).as_deref(), Some("172.20.0.5"));
        h.insert("x-keiko-proxy-secret", "rahasia-proxy".parse().unwrap());
        assert_eq!(ip(&h, &peer).as_deref(), Some("203.0.113.9"));
        assert_eq!(ip(&h, &"127.0.0.1:1".parse().unwrap()).as_deref(), Some("203.0.113.9"));
        h.remove("x-forwarded-for");
        assert_eq!(ip(&h, &peer), None, "dashboard tanpa proxy tepercaya tidak tahu IP pengguna");
        h.remove("x-keiko-proxy-secret");
        assert_eq!(ip(&h, &peer).as_deref(), Some("172.20.0.5"));
    }

    #[test]
    fn ipv6_clients_share_a_64_bucket() {
        assert_eq!(ip_key(&"2001:db8:1:2:aaaa::1".parse().unwrap()), ip_key(&"2001:db8:1:2:bbbb::9".parse().unwrap()));
        assert_ne!(ip_key(&"2001:db8:1:2::1".parse().unwrap()), ip_key(&"2001:db8:1:3::1".parse().unwrap()));
        assert_eq!(ip_key(&"::ffff:10.0.0.1".parse().unwrap()), "ip:10.0.0.1");
    }
}
