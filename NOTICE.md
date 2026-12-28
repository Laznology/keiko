# NOTICE

Keiko adalah implementasi ulang dari [9router](https://github.com/decolua/9router) (lisensi MIT, hak cipta decolua dan kontributor). Kode ditulis ulang dalam Rust dan TypeScript; tidak ada berkas sumber JavaScript asli yang disalin.

Data yang diturunkan dari repo asli (commit `e6214d7`, v0.6.5):

- `catalog/providers.json`: id, alias, base URL, format, header dan daftar model dari `open-sse/providers/registry/*.js`.
- `catalog/pricing.json`: tabel harga dari `open-sse/providers/pricing.js`.
- `catalog/router_caps.json`: `contextLength` per model di registry provider, serta entri persis `PROVIDER_CAPABILITIES` dan `MODEL_CAPABILITIES` dari `open-sse/providers/capabilities.js`, diekstrak statis oleh `scripts/extract-capabilities.mjs` (pola nama dan nilai bawaan tidak ikut).
- Aturan klasifikasi error dan cooldown di `crates/keiko-core/src/errors.rs` mengikuti `open-sse/config/errorConfig.js`.
- `dashboard/public/providers/*`: logo provider dari `public/providers/` di repo asli. Logo tetap milik masing-masing provider dan dipakai hanya untuk menandai providernya.
- Filter `dedup-log` dan tahap normalize RTK di `crates/keiko-core/src/rtk.rs` mengikuti `open-sse/rtk/`.

Ekstraksi dilakukan secara statis oleh `scripts/extract-catalog.mjs` (parse AST dengan acorn, hanya literal yang dievaluasi). Pemberitahuan hak cipta MIT asli disertakan di `LICENSE`.

`catalog/model_meta.json` diturunkan dari [LiteLLM](https://github.com/BerriAI/litellm) `model_prices_and_context_window.json` (lisensi MIT, hak cipta Berri AI) oleh `scripts/sync-model-meta.mjs`.
Untuk model provider `codex` (login ChatGPT), context window, modalitas input dan level reasoning diambil dari [OpenAI Codex](https://github.com/openai/codex) `codex-rs/models-manager/models.json` (lisensi Apache-2.0, hak cipta OpenAI).
