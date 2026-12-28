# Arsitektur Keiko

## Gambaran umum

```
Klien (OpenAI / Anthropic / Gemini / Ollama SDK, Claude Code, Codex, agen MCP)
        │
        ▼
┌──────────────────────────── keiko-gateway (Tokio + Axum, port 20128) ───────────────────────────┐
│ routes_v1.rs ── auth.rs (virtual key) ── budget.rs ── ratelimit.rs                             │
│      │                                                                                          │
│ pipeline.rs: resolusi model/combo → penghemat token → loop kandidat × akun → stream/non-stream │
│      │             │                      │                                                     │
│ keiko-core::translate  executor.rs (URL, auth, proxy, refresh OAuth)   fusion.rs (smart, fusion)    │
│      │                                                                                          │
│ logs.rs (writer batch) · telemetry.rs (OTLP + Prometheus) · alerts.rs (webhook budget)          │
│ mcp.rs (/mcp: agregasi tool, kebijakan, audit) · admin/* (API dashboard, RBAC, audit log)       │
└──────────────────────────────────────────────┬──────────────────────────────────────────────────┘
                                               │ sqlx
                                         PostgreSQL 16
                                               ▲
                     dashboard (Next.js 16, shadcn/ui) ── /api/gw proxy dengan cookie httpOnly
```

Gateway adalah satu biner. Semua state routing yang sering dibaca (katalog, combo, alias, koneksi terdekripsi, harga, setting) dimuat ke snapshot `Runtime` di memori dan dimuat ulang setiap kali admin mengubah konfigurasi. State cepat berubah (cooldown akun, round-robin, EWMA latensi, jendela rate limit, cache key) disimpan di `DashMap` per proses.

## Alur request chat

1. `routes_v1.rs` membuat `ReqCtx`: span OTEL `gen_ai.request` (induk dari header `traceparent`), IP klien (X-Forwarded-For hanya dipercaya dari loopback), header tersamar, body mentah.
2. `auth.rs` memvalidasi virtual key (hash SHA-256 berpepper, cache 10 detik, cek status dan kedaluwarsa).
3. `pipeline::chat`:
   - budget non-model (org, tim, proyek, pengguna, key) dicek; habis → HTTP 402;
   - rate limit RPM/TPM per key; terlampaui → HTTP 429;
   - nama model diselesaikan (`keiko_core::model`): combo → alias → `prefix/model` → tebakan awalan;
   - combo diekspansi (bersarang, anti-siklus) dan diurutkan sesuai strategi;
   - penghemat token RTK dan caveman diterapkan pada body klien.
4. `attempt_all` mencoba kandidat satu per satu. Per kandidat: cek izin model key, model nonaktif, budget model, format upstream; lalu tiap akun (urut prioritas, fill-first atau round-robin, akun cooldown dilewati). Error diklasifikasi `keiko_core::errors::classify`:

| Kondisi | Tindakan |
|---|---|
| Teks error berisi "rate limit", "quota exceeded", "capacity", "overloaded", dll., atau status 429 | Cooldown akun dengan backoff eksponensial 2 detik s.d. 5 menit, coba akun berikutnya |
| 401, 402, 403, 404 | Cooldown akun 2 menit, coba akun berikutnya |
| 4xx lain (konteks terlalu panjang, body salah) | Akun tidak di-cooldown, lanjut ke anggota combo berikutnya |
| 5xx, error jaringan | Cooldown transien 30 detik, coba akun berikutnya |

5. Sukses non-stream: respons diterjemahkan ke format klien, usage diambil dari format upstream. Sukses stream: task Tokio membaca SSE upstream, mengurai (`StreamDecoder`), menyandikan ulang ke format klien (`StreamEncoder`) atau meneruskan byte apa adanya bila formatnya sama, sambil mencatat TTFT dan usage.
6. `finalize`: hitung biaya (mikro-USD), catat ke budget secara atomik (`INSERT … ON CONFLICT DO UPDATE`), kirim webhook bila melewati ambang peringatan, metrik Prometheus, atribut span GenAI, lalu kirim `LogRecord` ke writer batch.

## Skema data

`crates/keiko-gateway/migrations/`:

| Tabel | Fungsi |
|---|---|
| `organizations`, `users`, `teams`, `team_members`, `projects` | Manajemen pengguna enterprise (RBAC owner/admin/member/viewer, SSO OIDC) |
| `virtual_keys` | Key per use case: hash, pemilik, tim, proyek, model diizinkan/diblokir, tool MCP diizinkan, RPM, TPM, kedaluwarsa, metadata |
| `budgets`, `budget_spend` | Budget per org/tim/proyek/pengguna/key/model dengan periode harian–total, ambang peringatan dan aksi blokir |
| `provider_connections` | Akun upstream; API key, access token dan refresh token terenkripsi AES-256-GCM |
| `provider_nodes`, `custom_models` | Provider kustom (deployment sendiri) dan model kustom |
| `combos`, `model_aliases`, `disabled_models`, `pricing_overrides`, `settings` | Konfigurasi routing dan harga |
| `provider_state` | Pilihan admin menyalakan atau mematikan provider. Tanpa pilihan, provider nyala bila punya akun aktif atau tidak butuh akun. Provider yang mati hilang dari semua daftar model dan ditolak di setiap jalur pemanggilan |
| `request_logs` | Satu baris per request: token input/output/cache read/cache write/reasoning, biaya, latensi total, TTFT, latensi upstream, daftar percobaan, header tersamar, body request mentah (JSONB atau teks), body respons, IP, user agent, trace id |
| `mcp_servers`, `mcp_call_logs` | Server MCP upstream (header/env terenkripsi) dan audit pemanggilan tool |
| `audit_logs` | Jejak perubahan oleh admin dan peristiwa login, beserta IP |
| `login_throttle`, `password_history` | Hitungan gagal login per email dan per IP, serta hash password lama |

## Pemetaan fitur 9router asli

Status: **Diporting** = perilaku setara; **Sebagian** = inti ada, detail tertentu belum; **Belum** = tidak ada di versi ini.

| Fitur 9router | Lokasi di 9router | Lokasi di Keiko | Status |
|---|---|---|---|
| Endpoint `/v1/chat/completions` | `src/app/api/v1/chat` | `routes_v1::chat_completions` | Diporting |
| `/v1/messages`, `count_tokens` (Claude Code) | `src/app/api/v1/messages` | `routes_v1::messages`, `count_tokens` (estimasi 4 karakter/token) | Diporting |
| `/v1/responses` (Codex) | `src/app/api/v1/responses` | `routes_v1::responses` | Diporting; `/v1/responses/compact` belum |
| `/v1/api/chat` gaya Ollama | `src/app/api/v1/api/chat` | `routes_v1::ollama_chat`, juga `/api/chat`, `/api/tags` | Diporting |
| `/v1beta/models/*` gaya Gemini | `src/app/api/v1beta` | `routes_v1::gemini`, `gemini_models` | Diporting |
| `/v1/models` + combo | `src/app/api/v1/models` | `routes_v1::list_models`, `get_model` | Diporting |
| Embeddings, image generation, TTS | `open-sse/handlers/` | `routes_v1::embeddings`, `images`, `speech`, `moderations` (passthrough provider OpenAI-compatible) | Sebagian |
| System One (model keputusan Clef, Jev, Drex, v1m) | `open-sse/handlers/systemoneCore.js` | `routes_v1::systemone`, `systemone.rs` (jalur per provider, body diteruskan, amplop `result` Cloudflare dibuka) | Diporting; kebijakan smart-switch di combo belum |
| STT, video, web search, web fetch | `open-sse/handlers/` | – | Belum |
| Registry provider (≈150) | `open-sse/providers/registry/` | `catalog/providers.json` via `keiko_core::catalog` | Diporting sebagai data; 96 provider dapat dirutekan |
| Translator OpenAI ↔ Claude ↔ Gemini ↔ Responses ↔ Ollama | `open-sse/translator/` | `keiko_core::translate::{claude, gemini, responses, ollama}` (request, respons, stream) | Diporting |
| Codex dengan akun ChatGPT | `open-sse/executors/codex.js` | `keiko_gateway::codex` (body, header akun, stream dirangkai untuk klien non-stream) | Sebagian: gambar, STT, dan gambar dari URL luar belum |
| Translator Kiro, Cursor, Vertex, Antigravity, CommandCode, provider "web" | `open-sse/translator/`, `executors/` | – (`Format::Unsupported`) | Belum |
| Resolusi nama model, prefix, tebakan provider | `open-sse/services/model.js` | `keiko_core::model` | Diporting |
| Combo fallback, round-robin (sticky) | `open-sse/services/combo.js` | `keiko_core::combo`, `pipeline::expand` | Diporting |
| Combo smart (router model) | `open-sse/services/combo.js` | `fusion::smart_pick` (`config.router_model`) | Sebagian: pilih satu indeks, tanpa kebijakan smart-switch-70/90 |
| Combo fusion (judge) | `handleFusionChat` | `fusion::fusion` (`config.judge_model`) | Sebagian: anggota dipanggil non-stream |
| Combo bersarang, tolak referensi melingkar | `src/sse/handlers/chat.js` | `combo::flatten`, `combo::has_cycle`, `admin::providers::upsert_combo` | Diporting |
| Multi-akun fill-first / round-robin | `src/sse/services/auth.js` | `pipeline::ordered_connections` | Diporting |
| Aturan cooldown & backoff | `open-sse/config/errorConfig.js` | `keiko_core::errors`, `state::apply_cooldown` | Diporting |
| Refresh token OAuth | `src/sse/services/tokenRefresh.js`, `backgroundTokenRefresh.js` | `executor::ensure_fresh`, `refresh_oauth`, job latar di `lib::spawn_background` | Sebagian: grant `refresh_token` generik; alur login baru ada untuk akun ChatGPT (`codex.rs`, alamat callback ditempel di dashboard), provider lain masih memasukkan token manual |
| Proxy keluar per koneksi | `open-sse/utils/proxyFetch.js` | `state::client_for` (HTTP/SOCKS), plus `HTTPS_PROXY` global | Sebagian: rotasi proxy pool belum |
| Capacity adapter media | `open-sse/services/capacityAdapter.js` | – | Belum |
| Penghemat token RTK | `open-sse/rtk/` | `keiko_core::rtk` (normalize, dedup-log, potong kepala/ekor, pengecualian tool baca) | Sebagian: filter git/pytest/go-test khusus belum |
| Caveman | `open-sse/rtk/caveman.js` | `pipeline::apply_savers` | Diporting |
| Headroom, Ponytail, pxpipe | `open-sse/rtk/`, `src/lib/pxpipe` | – | Belum |
| Header `X-9Router-Token-Saver: off` | `chatCore.js` | `routes_v1::make_ctx` | Diporting sebagai `x-keiko-token-saver: off` |
| Bypass request warmup Claude Code | `open-sse/utils/bypassHandler.js` | – | Belum |
| API key + batas model per key | `src/sse/services/keyAccess.js` | `auth::VirtualKey::allows_model` (glob, allow dan block) | Diporting dan diperluas |
| Setting `requireApiKey` | `settingsRepo.js` | `Settings::require_api_key` | Diporting |
| Login password, JWT cookie | `src/dashboardGuard.js` | `admin::auth::login` (Argon2id), `login_guard` (pembatasan percobaan, kebijakan password), cookie httpOnly di dashboard | Diporting dan diperluas |
| SSO OIDC | `src/lib/auth/` | `admin::auth::oidc_login`, `oidc_callback` | Diporting |
| SSO SAML | `@node-saml` | – | Belum |
| Provider node OpenAI/Anthropic-compatible | `src/lib/db/repos/nodesRepo.js` | `admin::providers::create_node` (+ Gemini, Responses, Ollama) | Diporting |
| Alias model, model nonaktif, override harga | `aliasRepo`, `disabledModelsRepo`, `pricingRepo` | `admin::providers` | Diporting |
| Pelacakan pemakaian & estimasi biaya | `usageRepo`, `docs/usage-by-key.md` | `request_logs`, `admin::observe::summary`, `timeseries` | Diporting dan diperluas |
| Halaman kuota (cooldown akun) | dashboard `quota` | `admin::observe::cooldowns`, Overview | Sebagian: pembaca kuota sisa per provider belum |
| Log request opsional (`ENABLE_REQUEST_LOGS`) | `logs/` | `logs.rs`, selalu aktif dengan setting body | Diporting dan diperluas |
| Health check `/api/health` | `src/app/api/health` | `lib::health` | Diporting |
| Tunnel Cloudflare / Tailscale | `src/lib/tunnel/` | – (pakai reverse proxy) | Belum |
| MITM IDE (Antigravity, Copilot, Kiro, Cursor) | `src/mitm/` | – | Belum, sengaja tidak diporting karena memasang sertifikat root dan mengubah DNS |
| Penulis konfigurasi CLI tool | `src/app/api/cli-tools/` | Halaman Integrations (cuplikan, tidak menulis berkas) | Sebagian |
| Cloud sync | `CLOUD_URL` | – | Belum |
| CLI npm + tray | `cli/` | Biner `keiko-gateway` + Docker | Belum |
| Skills `SKILL.md` | `skills/` | – | Belum |
| Dashboard providers, combos, endpoint, usage, settings, console log | `src/app/(dashboard)` | `dashboard/src/app/dashboard/*` | Diporting dengan desain baru |
| Dashboard playground | `src/app/(dashboard)` | Halaman Playground (`/admin/api/playground/*`) | Diporting dan diperluas: chat format OpenAI atau Anthropic, gambar, embedding, suara, moderasi, System One |
| Dashboard translator, proxy pools, mitm, cli-tools, skills | `src/app/(dashboard)` | – | Belum |

## Pemetaan fitur baru

| Fitur | Lokasi |
|---|---|
| 01 Model catalog lintas provider + model kustom | `keiko_core::catalog`, `catalog/*.json`, tabel `custom_models`, `admin::providers::catalog_models`, halaman Models |
| 02 Budgeting per tim, proyek, pengguna, key, model | `budget.rs`, tabel `budgets`/`budget_spend`, `admin::keys`, halaman Budgets |
| 03 Provider fallback | `pipeline::attempt_all`, combo, field `models` ad-hoc, budget model yang memicu fallback |
| 04 MCP gateway | `mcp.rs` (`/mcp`, HTTP dan stdio upstream, namespace `server__tool`, kebijakan per key dan per server, kredensial terenkripsi, audit), halaman MCP |
| 05 Virtual key management | `auth.rs`, tabel `virtual_keys`, `admin::keys`, halaman Virtual keys |
| 06 Unified interface | Format poros OpenAI di `keiko_core::translate`, satu `/v1` untuk semua provider |
| 07 Drop-in replacement | Endpoint OpenAI, Anthropic, Gemini, Ollama, Responses; halaman Integrations |
| 08 Built-in observability | `telemetry.rs` (OTLP/HTTP, atribut `gen_ai.*`, `traceparent`), `/metrics` Prometheus, Overview dan Request logs |
| Budget per API key | `NewKey.budget` di `admin::keys::create_key` |
| User management enterprise | `admin::org`, `admin::auth`, RBAC `auth::Role`, audit log, SSO OIDC dengan provisioning otomatis dan batas domain |
| Log per request (token input/output/cache, body mentah, waktu respons) | `logs.rs`, `pipeline::finalize`, `admin::observe::get_log`, dialog detail di halaman Request logs |
| Strategi combo tambahan: weighted, cheapest, least-latency | `keiko_core::combo` |
| Peringatan budget via webhook | `alerts.rs` |
| Provider aktif/nonaktif | Tabel `provider_state` (bawaan: nyala bila punya akun), `Runtime::provider_enabled`, `routes_v1::model_ids` (combo dan alias yang hanya menunjuk ke provider mati ikut disembunyikan), `pipeline::attempt_all`, `PUT /admin/api/catalog/providers/{id}/state`, grid kartu di halaman Providers |
| Playground | `admin::playground` menjalankan pipeline `/v1` dengan sesi dashboard; budget organisasi dan pengguna berlaku, log memakai user agent `keiko-playground` |
| Kalkulator token | `keiko_core::tokens` (tiktoken `o200k_base`/`cl100k_base`, persis untuk model OpenAI, perkiraan untuk lainnya), `POST /admin/api/tokens/count`, halaman Token calculator |
| Impor dari 9router | `admin::import9r`, `POST /admin/api/import/9router/preview` dan `POST /admin/api/import/9router` (admin, file maks 8 MB, dibaca di memori dan tidak disimpan), halaman Providers > Import from 9router. Membaca file Download Backup 9router (`providerConnections`, `providerNodes`, `proxyPools`, `customModels`); akun API key, tanpa key, dan login ChatGPT/Claude (refresh token dan masa berlaku; URL token dan client id dari definisi Keiko sendiri) ikut, beserta provider custom dan proxy yang dipakainya. Akun cookie, access token, dan login provider lain ditandai tidak bisa dipakai. Akun dengan pengaturan endpoint lain di `providerSpecificData` (region, account ID, Azure endpoint, project ID, dan sejenisnya) ditolak dengan alasannya, kecuali region Xiaomi token plan yang dipetakan ke URL region-nya. Akun yang pernah diimpor dikenali lewat kolom `import_ref` (`9router:<id>`), akun yang sudah ada lewat secret atau refresh token yang sama, atau untuk ChatGPT lewat workspace dan orang yang sama (user id atau email di token, karena `chatgpt_account_id` dipakai bersama satu workspace Team); rahasia tidak pernah dikirim balik atau masuk audit |
| Kalkulator budget | Tab Budget di Token calculator; `dashboard/src/lib/budget.ts` membagi satu budget dolar ke token input baru, input dari cache dan output menurut porsi input dan porsi cache, dengan harga dari `/admin/api/catalog/models` (termasuk harga override). Harga cache kosong dihitung sebagai harga input, seperti tagihan gateway; biaya tulis cache dan harga bertingkat konteks panjang tidak dihitung |
| Kuota akun login | `quota.rs`, `GET /admin/api/quota` dan `POST /admin/api/quota/{id}/refresh`, halaman Account limits. Login ChatGPT dibaca dari `/backend-api/wham/usage` (jendela 5 jam, mingguan, code review, Spark, label dari `limit_window_seconds`), login Claude dari `/api/oauth/usage` (5 jam, mingguan, mingguan per model, extra usage). Token diperbarui lewat `ensure_fresh` yang sama dengan request biasa, proxy akun dipakai, bacaan baik disimpan 5 menit, setelah 429 menunggu 3 menit, dan bacaan gagal menampilkan bacaan baik terakhir. Akun lain (API key dan login provider lain) hanya menampilkan jeda dari cooldown, karena Keiko belum membaca kuota mereka, padahal 9router sudah membaca kuota sebagian provider itu |
| Docs OpenAPI | `openapi.rs`: `GET /openapi.json` (kompatibel OpenAI) dan `/openapi/anthropic.json` dengan base URL dari `PUBLIC_GATEWAY_URL` atau header request, halaman API docs |

## Status pengujian

Dijalankan di lingkungan pengembangan dengan PostgreSQL 16 lokal:

- `cargo test -p keiko-core`: 39 tes unit (termasuk hitungan token OpenAI yang persis) (translator request/respons/stream tiap format, usage dan cache token, harga, glob, cooldown, combo, RTK, SSE parser).
- `cargo test -p keiko-gateway`: 17 tes unit + 25 tes integrasi end-to-end: provider nonaktif disembunyikan dari daftar model OpenAI, Gemini dan Ollama serta ditolak secara langsung, lewat alias, combo, fallback ad-hoc, embeddings dan `/v1/messages`; playground dengan sesi (RBAC, stream, log, budget pengguna); kalkulator token dan dokumen OpenAPI; System One; login ChatGPT dan chat lewat Codex tiruan, refresh token sekali pakai saat request paralel, penguncian login per akun dan per IP, tebakan paralel, kebijakan dan kewajiban ganti password, audit login, auth key dan kontrol akses model, fallback akun dan cooldown 429, fallback combo lintas provider dengan error 401 dan error konteks, terjemahan OpenAI→Anthropic non-stream dan stream dengan token cache, klien Anthropic stream→upstream OpenAI, budget key memblokir setelah limit, log request lengkap (body mentah, header tersamar, latensi, TTFT, trace id), budget model memicu fallback combo, rate limit RPM, passthrough embeddings, MCP gateway (initialize, tools/list terfilter, tools/call, penolakan kebijakan, audit), RBAC member vs admin, daftar model dan health, klien Gemini (non-stream dan stream) dan klien Ollama (non-stream dan NDJSON) ke upstream OpenAI.
- `cargo clippy --workspace --all-targets`: 0 peringatan.
- Dashboard: `pnpm test` (hitungan budget), `pnpm typecheck` dan `pnpm build` lulus; image Docker dashboard dibangun dengan pnpm. Endpoint playground, kalkulator token, docs dan saklar provider dicek lewat proxy dashboard terhadap gateway yang berjalan dan upstream tiruan.
- Ekspor OTLP dicek dengan penerima OTLP/HTTP tiruan: span terkirim dengan atribut `gen_ai.*` dan trace id dari `traceparent` dipertahankan; `/metrics` memuat `keiko_requests_total` dan `keiko_tokens_total`.

Belum diuji: login dan chat dengan akun ChatGPT sungguhan, provider sungguhan (tanpa API key), alur SSO OIDC dengan IdP sungguhan, server MCP stdio, refresh token OAuth, strategi smart dan fusion terhadap model sungguhan, upstream berformat Gemini dan Responses (hanya translator unitnya yang diuji).

## Metadata model dan reasoning

`catalog/model_meta.json` dibuat oleh `scripts/sync-model-meta.mjs`. Untuk tiap model katalog isinya batas input (token terbanyak untuk prompt; batas jawaban terpisah di `max_output`), modalitas input dan output, serta level reasoning yang diterima provider. Tiap field diambil dari sumber paling spesifik yang punya nilainya:

1. Daftar model Codex milik OpenAI (`codex-rs/models-manager/models.json`, Apache-2.0), hanya untuk provider `codex`: `context_window` untuk model biasa, `max_context_window` untuk varian `[1m]`, `input_modalities`, dan `supported_reasoning_levels` tanpa `ultra` dan `persistent` (mode di klien Codex).
2. Angka provider itu sendiri di 9router: `contextLength` di registry dan entri persis `PROVIDER_CAPABILITIES` (`catalog/router_caps.json`, dari `scripts/extract-capabilities.mjs`).
3. Entri LiteLLM untuk provider yang melayani model (`model_prices_and_context_window.json`, MIT).
4. Angka pembuat model: entri persis `MODEL_CAPABILITIES` 9router, lalu listing LiteLLM milik pembuatnya. Field ini dicatat di `maker` dan tampil dengan tanda ≈.

Pola nama dan nilai bawaan 200.000 milik 9router tidak dipakai. Angka yang sama dengan batas input ditambah batas output dari sumber lain dibaca sebagai seluruh window, jadi yang disimpan batas inputnya. Varian router seperti `-thinking`, `[1m]` atau `-high` memakai data model dasarnya bila tidak punya angka sendiri. Yang tidak ada di sumber mana pun tampil sebagai Unknown. `src` mencatat sumber tiap field.

`keiko_core::reasoning` membaca level yang diminta klien di formatnya sendiri (`reasoning_effort`, `reasoning.effort`, `output_config.effort` atau budget thinking Anthropic, `thinkingConfig` Gemini), menyesuaikannya ke level terdekat yang didukung model, lalu menulisnya di format provider. Model Anthropic yang mendukung effort mendapat `output_config.effort` dan, bila didukung, thinking adaptif. Level yang dikirim tampil di header `x-keiko-reasoning-effort`, dan `/v1/models` mencantumkan `max_input_tokens` (juga sebagai `context_window`), `max_output_tokens`, `input_modalities`, `output_modalities` dan `reasoning.levels` agar harness bisa memilih level yang tersedia.
