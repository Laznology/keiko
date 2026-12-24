//! Rate limit per virtual key (RPM dan TPM) dengan jendela tetap satu menit, di memori.

use std::time::{Duration, Instant};
use uuid::Uuid;

use crate::state::AppStateInner;

#[derive(Debug, Clone, Copy)]
pub struct Window {
    pub started: Instant,
    pub requests: u32,
    pub tokens: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Limited {
    Rpm(u32),
    Tpm(i64),
}

impl AppStateInner {
    /// Cek dan catat satu request. `est_tokens` adalah estimasi token input.
    pub fn check_rate(&self, key: Uuid, rpm: Option<i32>, tpm: Option<i32>, est_tokens: i64) -> Result<(), Limited> {
        if rpm.is_none() && tpm.is_none() {
            return Ok(());
        }
        let now = Instant::now();
        let mut w = self.rate.entry(key).or_insert(Window { started: now, requests: 0, tokens: 0 });
        if now.duration_since(w.started) >= Duration::from_secs(60) {
            *w = Window { started: now, requests: 0, tokens: 0 };
        }
        if let Some(r) = rpm {
            if w.requests >= r.max(0) as u32 {
                return Err(Limited::Rpm(r as u32));
            }
        }
        if let Some(t) = tpm {
            if w.tokens + est_tokens > t as i64 && w.requests > 0 {
                return Err(Limited::Tpm(t as i64));
            }
        }
        w.requests += 1;
        Ok(())
    }

    /// Tambahkan token aktual setelah request selesai.
    pub fn add_rate_tokens(&self, key: Uuid, tokens: i64) {
        if let Some(mut w) = self.rate.get_mut(&key) {
            w.tokens += tokens;
        }
    }
}
