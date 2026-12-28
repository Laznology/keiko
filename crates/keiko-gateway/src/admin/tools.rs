//! Alat bantu dashboard: kalkulator token dengan perkiraan biaya.

use axum::extract::State;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use keiko_core::model::{resolve, Resolved};
use keiko_core::tokens::{count_messages, count_text};

use crate::auth::{Admin, ApiError, Role};
use crate::state::AppState;

/// Teks terpanjang yang dihitung dalam satu request, dalam byte.
const MAX_TEXT_BYTES: usize = 4 * 1024 * 1024;

#[derive(Deserialize)]
pub struct CountReq {
    pub model: String,
    /// Teks polos. Diabaikan bila `messages` diisi.
    pub text: Option<String>,
    /// Pesan chat format OpenAI.
    pub messages: Option<Vec<Value>>,
    /// Perkiraan token output untuk menghitung biaya total.
    #[serde(default)]
    pub output_tokens: i64,
}

/// Hitung token input untuk satu model dan perkirakan biayanya dari tabel harga.
pub async fn count_tokens(State(s): State<AppState>, a: Admin, Json(r): Json<CountReq>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Viewer)?;
    let rt = s.rt();
    let (provider, model) = match resolve(r.model.trim(), &rt.catalog, &rt.aliases, &rt.combo_names()) {
        Resolved::Direct { provider, model } => (provider, model),
        Resolved::Combo(_) => return Err(ApiError::bad("pilih satu model; anggota combo bisa memakai tokenizer berbeda")),
    };
    let size = r.text.as_ref().map(|t| t.len()).unwrap_or(0) + r.messages.as_ref().map(|m| m.iter().map(|x| x.to_string().len()).sum()).unwrap_or(0);
    if size > MAX_TEXT_BYTES {
        return Err(ApiError::bad("teks terlalu panjang untuk dihitung; batasnya 4 MB"));
    }
    let count = match (&r.messages, &r.text) {
        (Some(m), _) => count_messages(&model, m),
        (None, Some(t)) => count_text(&model, t),
        (None, None) => return Err(ApiError::bad("isi text atau messages")),
    };
    let output = r.output_tokens.max(0);
    let price = rt.pricing.lookup(&provider, &model);
    let usd = |tokens: i64, per_million: f64| tokens as f64 * per_million / 1_000_000.0;
    let cost = price.map(|p| {
        let (i, o) = (usd(count.tokens, p.input), usd(output, p.output));
        json!({"input_usd": i, "output_usd": o, "total_usd": i + o})
    });
    let context_window = rt.catalog.get(&provider).and_then(|p| p.models.iter().find(|m| m.id == model)).and_then(|m| m.context_window);
    Ok(Json(json!({
        "provider": provider, "model": model, "tokens": count.tokens, "exact": count.exact, "encoding": count.encoding,
        "output_tokens": output, "context_window": context_window, "pricing": price, "cost": cost,
    })))
}
