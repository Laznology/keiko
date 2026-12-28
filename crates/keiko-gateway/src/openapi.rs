//! Dokumen OpenAPI 3.1 untuk endpoint yang kompatibel dengan OpenAI dan Anthropic.
//!
//! Dokumennya dibangun saat diminta supaya `servers` berisi base URL keiko yang dipakai
//! klien: `PUBLIC_GATEWAY_URL` bila diatur, atau alamat dari header request.

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth::{Admin, ApiError, Role};
use crate::state::AppState;

/// Dua keluarga API yang didokumentasikan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flavor {
    Openai,
    Anthropic,
}

impl Flavor {
    pub fn parse(s: &str) -> Option<Flavor> {
        match s {
            "openai" => Some(Flavor::Openai),
            "anthropic" => Some(Flavor::Anthropic),
            _ => None,
        }
    }
}

fn error_schema() -> Value {
    json!({
        "type": "object",
        "properties": {"error": {"type": "object", "properties": {"message": {"type": "string"}, "type": {"type": "string"}, "code": {"type": ["string", "integer", "null"]}}}}
    })
}

fn errors(schema: &str) -> Value {
    let r = |d: &str| json!({"description": d, "content": {"application/json": {"schema": {"$ref": format!("#/components/schemas/{schema}")}}}});
    json!({
        "400": r("Body tidak valid."),
        "401": r("Virtual key tidak ada, salah, dicabut atau kedaluwarsa."),
        "402": r("Budget key, pengguna, tim, proyek atau organisasi habis."),
        "403": r("Key tidak boleh memakai model ini, atau providernya dinonaktifkan."),
        "404": r("Model atau combo tidak dikenal."),
        "429": r("Rate limit key terlampaui, atau semua akun provider sedang cooldown."),
        "503": r("Belum ada akun provider yang bisa menjawab.")
    })
}

fn trace_headers() -> Value {
    json!({
        "x-keiko-trace-id": {"description": "Trace id request, sama dengan yang tercatat di log dan OTEL.", "schema": {"type": "string"}},
        "x-keiko-provider": {"description": "Provider yang akhirnya menjawab.", "schema": {"type": "string"}},
        "x-keiko-model": {"description": "Model upstream yang akhirnya menjawab.", "schema": {"type": "string"}}
    })
}

fn json_body(schema: &str) -> Value {
    json!({"required": true, "content": {"application/json": {"schema": {"$ref": format!("#/components/schemas/{schema}")}}}})
}

fn ok_json(description: &str, schema: &str, stream: bool) -> Value {
    let mut content = json!({"application/json": {"schema": {"$ref": format!("#/components/schemas/{schema}")}}});
    if stream {
        content["text/event-stream"] = json!({"schema": {"type": "string", "description": "Server-sent events. Tiap event `data:` berisi satu chunk; stream OpenAI ditutup dengan `data: [DONE]`."}});
    }
    json!({"description": description, "headers": trace_headers(), "content": content})
}

fn models_path() -> Value {
    json!({
        "/v1/models": {"get": {
            "operationId": "listModels", "tags": ["Models"], "summary": "Daftar model yang boleh dipakai key ini",
            "description": "Berisi model dari provider yang terhubung dan aktif, ditambah combo dan alias. Provider yang dinonaktifkan admin tidak muncul.",
            "responses": {"200": {"description": "Daftar model.", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ModelList"}}}}, "401": {"description": "Key tidak valid."}}
        }},
        "/v1/models/{model}": {"get": {
            "operationId": "getModel", "tags": ["Models"], "summary": "Satu model",
            "parameters": [{"name": "model", "in": "path", "required": true, "schema": {"type": "string"}, "description": "Id model, misalnya `openai/gpt-4o`. Garis miring boleh apa adanya."}],
            "responses": {"200": {"description": "Model.", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Model"}}}}, "404": {"description": "Model tidak ada atau tidak boleh dipakai."}}
        }}
    })
}

fn model_schemas() -> Value {
    json!({
        "Model": {"type": "object", "required": ["id", "object", "owned_by"], "properties": {"id": {"type": "string", "example": "openai/gpt-4o"}, "object": {"const": "model"}, "created": {"type": "integer"}, "owned_by": {"type": "string", "description": "Id provider, atau `combo` dan `alias`."}}},
        "ModelList": {"type": "object", "properties": {"object": {"const": "list"}, "data": {"type": "array", "items": {"$ref": "#/components/schemas/Model"}}}}
    })
}

fn model_field() -> Value {
    json!({"type": "string", "description": "`provider/model`, nama combo, atau alias. Lihat `GET /v1/models`.", "example": "openai/gpt-4o"})
}

fn openai(base: &str) -> Value {
    let mut paths = models_path();
    let p = paths.as_object_mut().expect("objek");
    p.insert("/v1/chat/completions".into(), json!({"post": {
        "operationId": "createChatCompletion", "tags": ["Chat"], "summary": "Chat completions",
        "description": "Kompatibel dengan OpenAI Chat Completions. Request diterjemahkan otomatis bila provider tujuan memakai format lain (Anthropic, Gemini, Responses, Ollama).",
        "parameters": [{"name": "x-keiko-token-saver", "in": "header", "schema": {"type": "string", "enum": ["on", "off"]}, "description": "Matikan penghemat token untuk request ini dengan `off`."}],
        "requestBody": json_body("ChatCompletionRequest"),
        "responses": {"200": ok_json("Jawaban, atau stream bila `stream` true.", "ChatCompletion", true)}
    }}));
    p.insert("/v1/responses".into(), json!({"post": {
        "operationId": "createResponse", "tags": ["Chat"], "summary": "Responses",
        "description": "Kompatibel dengan OpenAI Responses API.",
        "requestBody": {"required": true, "content": {"application/json": {"schema": {"type": "object", "required": ["model", "input"], "properties": {"model": model_field(), "input": {"oneOf": [{"type": "string"}, {"type": "array", "items": {"type": "object"}}]}, "instructions": {"type": "string"}, "stream": {"type": "boolean"}, "tools": {"type": "array", "items": {"type": "object"}}, "max_output_tokens": {"type": "integer"}}}}}},
        "responses": {"200": ok_json("Objek response, atau stream event `response.*`.", "Object", true)}
    }}));
    p.insert("/v1/embeddings".into(), json!({"post": {
        "operationId": "createEmbedding", "tags": ["Embeddings"], "summary": "Embeddings",
        "description": "Diteruskan ke provider yang kompatibel dengan OpenAI.",
        "requestBody": {"required": true, "content": {"application/json": {"schema": {"type": "object", "required": ["model", "input"], "properties": {"model": model_field(), "input": {"oneOf": [{"type": "string"}, {"type": "array", "items": {"type": "string"}}]}, "dimensions": {"type": "integer"}, "encoding_format": {"type": "string", "enum": ["float", "base64"]}}}}}},
        "responses": {"200": ok_json("Vektor embedding.", "EmbeddingList", false)}
    }}));
    p.insert("/v1/images/generations".into(), json!({"post": {
        "operationId": "createImage", "tags": ["Images"], "summary": "Buat gambar",
        "requestBody": {"required": true, "content": {"application/json": {"schema": {"type": "object", "required": ["model", "prompt"], "properties": {"model": model_field(), "prompt": {"type": "string"}, "n": {"type": "integer", "minimum": 1}, "size": {"type": "string", "example": "1024x1024"}, "response_format": {"type": "string", "enum": ["url", "b64_json"]}}}}}},
        "responses": {"200": ok_json("Gambar sebagai URL atau base64.", "ImageList", false)}
    }}));
    p.insert("/v1/audio/speech".into(), json!({"post": {
        "operationId": "createSpeech", "tags": ["Audio"], "summary": "Teks ke suara",
        "requestBody": {"required": true, "content": {"application/json": {"schema": {"type": "object", "required": ["model", "input", "voice"], "properties": {"model": model_field(), "input": {"type": "string"}, "voice": {"type": "string", "example": "alloy"}, "response_format": {"type": "string", "enum": ["mp3", "opus", "aac", "flac", "wav", "pcm"]}}}}}},
        "responses": {"200": {"description": "Berkas audio.", "headers": trace_headers(), "content": {"audio/mpeg": {"schema": {"type": "string", "format": "binary"}}}}}
    }}));
    p.insert("/v1/moderations".into(), json!({"post": {
        "operationId": "createModeration", "tags": ["Moderations"], "summary": "Moderasi",
        "requestBody": {"required": true, "content": {"application/json": {"schema": {"type": "object", "required": ["model", "input"], "properties": {"model": model_field(), "input": {"oneOf": [{"type": "string"}, {"type": "array", "items": {"type": "string"}}]}}}}}},
        "responses": {"200": ok_json("Hasil moderasi.", "Object", false)}
    }}));
    p.insert("/v1/systemone".into(), json!({"post": {
        "operationId": "systemOne", "tags": ["System One"], "summary": "Model keputusan System One",
        "description": "Untuk model keputusan seperti Clef, Jev, Drex dan v1m. Body diteruskan apa adanya; isi `questions` untuk model keputusan atau `fields` untuk model ekstraksi.",
        "requestBody": {"required": true, "content": {"application/json": {"schema": {"type": "object", "required": ["model", "state"], "properties": {"model": model_field(), "state": {"description": "Konteks yang dinilai, teks atau objek."}, "questions": {"type": "object", "additionalProperties": true, "description": "Nama pertanyaan → tipe jawaban yang diharapkan."}, "fields": {"type": "object", "additionalProperties": true}}}}}},
        "responses": {"200": ok_json("Jawaban model, misalnya `answers`.", "Object", false)}
    }}));
    for (path, item) in p.iter_mut() {
        if path.starts_with("/v1/models") {
            continue;
        }
        if let Some(op) = item.get_mut("post") {
            let mut r = errors("Error");
            if let (Some(target), Some(ok)) = (r.as_object_mut(), op["responses"].as_object()) {
                target.extend(ok.clone());
            }
            op["responses"] = r;
        }
    }
    let mut schemas = model_schemas();
    let s = schemas.as_object_mut().expect("objek");
    s.insert("Error".into(), error_schema());
    s.insert("Object".into(), json!({"type": "object", "additionalProperties": true}));
    s.insert("ChatMessage".into(), json!({"type": "object", "required": ["role"], "properties": {"role": {"type": "string", "enum": ["system", "developer", "user", "assistant", "tool"]}, "content": {"oneOf": [{"type": "string"}, {"type": "array", "items": {"type": "object"}}, {"type": "null"}]}, "name": {"type": "string"}, "tool_calls": {"type": "array", "items": {"type": "object"}}, "tool_call_id": {"type": "string"}}}));
    s.insert("ChatCompletionRequest".into(), json!({"type": "object", "required": ["model", "messages"], "properties": {
        "model": model_field(),
        "messages": {"type": "array", "items": {"$ref": "#/components/schemas/ChatMessage"}},
        "stream": {"type": "boolean", "default": false},
        "stream_options": {"type": "object", "properties": {"include_usage": {"type": "boolean"}}},
        "temperature": {"type": "number"}, "top_p": {"type": "number"},
        "max_tokens": {"type": "integer"}, "max_completion_tokens": {"type": "integer"},
        "tools": {"type": "array", "items": {"type": "object"}}, "tool_choice": {},
        "response_format": {"type": "object"}, "reasoning_effort": {"type": "string"},
        "models": {"type": "array", "items": {"type": "string"}, "description": "Tambahan keiko: model cadangan yang dicoba berurutan bila `model` gagal."}
    }}));
    s.insert("Usage".into(), json!({"type": "object", "properties": {"prompt_tokens": {"type": "integer"}, "completion_tokens": {"type": "integer"}, "total_tokens": {"type": "integer"}, "prompt_tokens_details": {"type": "object", "properties": {"cached_tokens": {"type": "integer"}}}}}));
    s.insert("ChatCompletion".into(), json!({"type": "object", "properties": {"id": {"type": "string"}, "object": {"const": "chat.completion"}, "created": {"type": "integer"}, "model": {"type": "string"}, "choices": {"type": "array", "items": {"type": "object", "properties": {"index": {"type": "integer"}, "message": {"$ref": "#/components/schemas/ChatMessage"}, "finish_reason": {"type": ["string", "null"]}}}}, "usage": {"$ref": "#/components/schemas/Usage"}}}));
    s.insert("EmbeddingList".into(), json!({"type": "object", "properties": {"object": {"const": "list"}, "model": {"type": "string"}, "data": {"type": "array", "items": {"type": "object", "properties": {"index": {"type": "integer"}, "embedding": {"oneOf": [{"type": "array", "items": {"type": "number"}}, {"type": "string"}]}}}}, "usage": {"$ref": "#/components/schemas/Usage"}}}));
    s.insert("ImageList".into(), json!({"type": "object", "properties": {"created": {"type": "integer"}, "data": {"type": "array", "items": {"type": "object", "properties": {"url": {"type": "string"}, "b64_json": {"type": "string"}, "revised_prompt": {"type": "string"}}}}}}));
    json!({
        "openapi": "3.1.0",
        "info": {"title": "Keiko API kompatibel OpenAI", "version": env!("CARGO_PKG_VERSION"), "description": "Pakai SDK OpenAI apa pun dengan base URL di bawah dan virtual key keiko sebagai API key."},
        "servers": [{"url": format!("{base}/v1"), "description": "Base URL untuk SDK OpenAI"}],
        "security": [{"bearer": []}],
        "tags": [{"name": "Chat"}, {"name": "Models"}, {"name": "Embeddings"}, {"name": "Images"}, {"name": "Audio"}, {"name": "Moderations"}, {"name": "System One"}],
        "paths": strip_v1(paths),
        "components": {"securitySchemes": {"bearer": {"type": "http", "scheme": "bearer", "description": "Virtual key keiko, `sk-9r-…`."}}, "schemas": schemas}
    })
}

/// Path ditulis relatif terhadap server pertama (`…/v1`), seperti dokumen resmi OpenAI.
fn strip_v1(paths: Value) -> Value {
    Value::Object(paths.as_object().map(|o| o.iter().map(|(k, v)| (k.strip_prefix("/v1").unwrap_or(k).to_string(), v.clone())).collect()).unwrap_or_default())
}

fn anthropic(base: &str) -> Value {
    let content_block = json!({"type": "object", "required": ["type"], "properties": {"type": {"type": "string", "enum": ["text", "image", "document", "tool_use", "tool_result", "thinking"]}, "text": {"type": "string"}, "cache_control": {"type": "object", "properties": {"type": {"const": "ephemeral"}}}}});
    let request = json!({"type": "object", "required": ["model", "max_tokens", "messages"], "properties": {
        "model": model_field(),
        "max_tokens": {"type": "integer", "minimum": 1},
        "system": {"oneOf": [{"type": "string"}, {"type": "array", "items": {"$ref": "#/components/schemas/ContentBlock"}}]},
        "messages": {"type": "array", "items": {"type": "object", "required": ["role", "content"], "properties": {"role": {"type": "string", "enum": ["user", "assistant"]}, "content": {"oneOf": [{"type": "string"}, {"type": "array", "items": {"$ref": "#/components/schemas/ContentBlock"}}]}}}},
        "stream": {"type": "boolean", "default": false},
        "temperature": {"type": "number"}, "top_p": {"type": "number"}, "stop_sequences": {"type": "array", "items": {"type": "string"}},
        "tools": {"type": "array", "items": {"type": "object"}}, "tool_choice": {"type": "object"}, "thinking": {"type": "object"}
    }});
    let usage = json!({"type": "object", "properties": {"input_tokens": {"type": "integer"}, "output_tokens": {"type": "integer"}, "cache_read_input_tokens": {"type": "integer"}, "cache_creation_input_tokens": {"type": "integer"}}});
    let message = json!({"type": "object", "properties": {"id": {"type": "string"}, "type": {"const": "message"}, "role": {"const": "assistant"}, "model": {"type": "string"}, "content": {"type": "array", "items": {"$ref": "#/components/schemas/ContentBlock"}}, "stop_reason": {"type": ["string", "null"]}, "usage": {"$ref": "#/components/schemas/Usage"}}});
    let err = json!({"type": "object", "properties": {"type": {"const": "error"}, "error": {"type": "object", "properties": {"type": {"type": "string"}, "message": {"type": "string"}}}}});
    let mut responses = errors("Error");
    responses["200"] = json!({"description": "Pesan, atau stream event `message_start` sampai `message_stop` bila `stream` true.", "headers": trace_headers(), "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Message"}}, "text/event-stream": {"schema": {"type": "string"}}}});
    let mut paths = models_path();
    let p = paths.as_object_mut().expect("objek");
    let version = json!({"name": "anthropic-version", "in": "header", "schema": {"type": "string", "example": "2023-06-01"}, "description": "Diterima demi kompatibilitas SDK; tidak mengubah perilaku."});
    p.insert("/v1/messages".into(), json!({"post": {
        "operationId": "createMessage", "tags": ["Messages"], "summary": "Messages",
        "description": "Kompatibel dengan Anthropic Messages API. Model provider lain bisa dipanggil dari sini; request dan respons diterjemahkan otomatis.",
        "parameters": [version.clone()], "requestBody": json_body("MessageRequest"), "responses": responses
    }}));
    p.insert("/v1/messages/count_tokens".into(), json!({"post": {
        "operationId": "countTokens", "tags": ["Messages"], "summary": "Perkirakan token input",
        "description": "Perkiraan kasar sekitar 4 karakter per token, bukan tokenizer resmi model.",
        "parameters": [version], "requestBody": json_body("MessageRequest"),
        "responses": {"200": {"description": "Jumlah token.", "content": {"application/json": {"schema": {"type": "object", "properties": {"input_tokens": {"type": "integer"}}}}}}, "401": {"description": "Key tidak valid."}}
    }}));
    let mut schemas = model_schemas();
    let s = schemas.as_object_mut().expect("objek");
    s.insert("Error".into(), err);
    s.insert("ContentBlock".into(), content_block);
    s.insert("MessageRequest".into(), request);
    s.insert("Usage".into(), usage);
    s.insert("Message".into(), message);
    json!({
        "openapi": "3.1.0",
        "info": {"title": "Keiko API kompatibel Anthropic", "version": env!("CARGO_PKG_VERSION"), "description": "Pakai SDK Anthropic atau Claude Code dengan base URL di bawah dan virtual key keiko sebagai API key."},
        "servers": [{"url": base, "description": "Base URL untuk SDK Anthropic (tanpa /v1)"}],
        "security": [{"apiKey": []}, {"bearer": []}],
        "tags": [{"name": "Messages"}, {"name": "Models"}],
        "paths": paths,
        "components": {"securitySchemes": {"apiKey": {"type": "apiKey", "in": "header", "name": "x-api-key", "description": "Virtual key keiko, `sk-9r-…`."}, "bearer": {"type": "http", "scheme": "bearer"}}, "schemas": schemas}
    })
}

/// Dokumen OpenAPI untuk `base`, alamat gateway tanpa garis miring di akhir.
pub fn spec(flavor: Flavor, base: &str) -> Value {
    let base = base.trim_end_matches('/');
    match flavor {
        Flavor::Openai => openai(base),
        Flavor::Anthropic => anthropic(base),
    }
}

/// Alamat gateway seperti yang dilihat klien.
pub fn base_url(state: &AppState, headers: &HeaderMap) -> String {
    if let Some(u) = &state.cfg.public_url {
        return u.trim_end_matches('/').to_string();
    }
    let get = |k: &str| headers.get(k).and_then(|v| v.to_str().ok()).map(|v| v.split(',').next().unwrap_or("").trim().to_string()).filter(|v| !v.is_empty());
    let host = get("x-forwarded-host").or_else(|| get("host")).unwrap_or_else(|| "localhost:20128".into());
    let proto = get("x-forwarded-proto").unwrap_or_else(|| "http".into());
    format!("{proto}://{host}")
}

pub async fn openai_json(State(s): State<AppState>, headers: HeaderMap) -> Response {
    Json(spec(Flavor::Openai, &base_url(&s, &headers))).into_response()
}

pub async fn anthropic_json(State(s): State<AppState>, headers: HeaderMap) -> Response {
    Json(spec(Flavor::Anthropic, &base_url(&s, &headers))).into_response()
}

#[derive(Deserialize)]
pub struct DocsQuery {
    pub flavor: String,
    /// Base URL yang ditampilkan dashboard. Bila kosong, dipakai alamat gateway sendiri.
    pub base: Option<String>,
}

/// Dokumen untuk halaman docs di dashboard, dengan base URL yang sama dengan halaman Integrations.
pub async fn for_dashboard(State(s): State<AppState>, a: Admin, headers: HeaderMap, Query(q): Query<DocsQuery>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Viewer)?;
    let flavor = Flavor::parse(&q.flavor).ok_or_else(|| ApiError::bad("flavor harus openai atau anthropic"))?;
    let base = match q.base.filter(|b| !b.is_empty()) {
        Some(b) => {
            let u = url::Url::parse(&b).map_err(|_| ApiError::bad("base harus URL lengkap"))?;
            if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none() {
                return Err(ApiError::bad("base harus URL http atau https"));
            }
            b
        }
        None => base_url(&s, &headers),
    };
    Ok(Json(spec(flavor, &base)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refs(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::Object(o) => {
                if let Some(r) = o.get("$ref").and_then(|r| r.as_str()) {
                    out.push(r.trim_start_matches("#/components/schemas/").to_string());
                }
                o.values().for_each(|x| refs(x, out));
            }
            Value::Array(a) => a.iter().for_each(|x| refs(x, out)),
            _ => {}
        }
    }

    #[test]
    fn every_reference_resolves_and_servers_use_the_base() {
        for f in [Flavor::Openai, Flavor::Anthropic] {
            let doc = spec(f, "https://keiko.contoh.id/");
            let mut r = vec![];
            refs(&doc, &mut r);
            for name in r {
                assert!(doc["components"]["schemas"].get(&name).is_some(), "{f:?}: {name} tidak ada");
            }
            assert!(doc["servers"][0]["url"].as_str().unwrap().starts_with("https://keiko.contoh.id"));
        }
        let o = spec(Flavor::Openai, "http://gw");
        assert_eq!(o["servers"][0]["url"], "http://gw/v1");
        assert!(o["paths"].get("/chat/completions").is_some() && o["paths"]["/chat/completions"]["post"]["responses"].get("402").is_some());
        assert!(spec(Flavor::Anthropic, "http://gw")["paths"].get("/v1/messages").is_some());
    }
}
