# Keiko

Implementasi ulang [9router](https://github.com/decolua/9router) dengan gateway **Rust (Tokio + Axum)**, dashboard **Next.js 16 + shadcn/ui**, dan **PostgreSQL**. Satu endpoint kompatibel OpenAI, Anthropic, Gemini dan Ollama yang merutekan request ke banyak provider, dengan fallback otomatis, budget per virtual key, manajemen pengguna, MCP gateway, tracing OpenTelemetry dan log lengkap per request.

## Isi monorepo

| Path | Isi |
|---|---|
| `crates/keiko-core` | Logika murni tanpa I/O: katalog provider, resolusi model, translator format, akuntansi token, harga, aturan cooldown, strategi combo, penghemat token RTK |
| `crates/keiko-gateway` | Server HTTP: pipeline routing, executor upstream, budget, virtual key, RBAC, log request, OTEL, Prometheus, MCP gateway, API admin |
| `crates/keiko-gateway/migrations` | Skema PostgreSQL (dijalankan otomatis saat start) |
| `crates/keiko-gateway/tests` | Tes integrasi end-to-end (gateway + Postgres + upstream tiruan) |
| `catalog/` | 151 provider dan 1.613 model, plus tabel harga, diekstrak statis dari registry 9router |
| `dashboard/` | Konsol Next.js di `/dashboard` (shadcn/ui, design token CSS) |
| `docs/ARSITEKTUR.md` | Arsitektur dan pemetaan fitur lama/baru ke kode |
| `scripts/` | Ekstraktor katalog dan skrip tes |

## Deploy di server

Image siap pakai ada di `ghcr.io/laznology/keiko-gateway` dan `ghcr.io/laznology/keiko-dashboard`. `docker-compose.yml` di akar repo memakai image itu. Di server dengan Docker cukup `git clone`, `cd keiko`, `sh setup.sh`, lalu `docker compose up -d`. Langkah lengkap, HTTPS dengan Caddy, update, rollback dan backup ada di [docs/DEPLOY.md](docs/DEPLOY.md).

## Menjalankan dengan Docker Compose

```bash
sh setup.sh
docker compose up -d
docker compose --profile observability up -d jaeger
```

`setup.sh` membuat `.env` dengan rahasia acak; `.env.example` berisi semua pilihan lainnya. Untuk membangun image dari source (misalnya setelah mengubah kode, atau di server ARM), tambahkan `docker-compose.build.yml`:

```bash
docker compose -f docker-compose.yml -f docker-compose.build.yml up -d --build
```

- Gateway: `http://localhost:20128` (API `/v1`, MCP `/mcp`, metrik `/metrics`, health `/api/health`)
- Dashboard: `http://localhost:3000`
- Jaeger (opsional): `http://localhost:16686`, lalu isi `OTEL_EXPORTER_OTLP_ENDPOINT=http://jaeger:4318` di `.env`

Login pertama memakai `INITIAL_ADMIN_EMAIL` dan `INITIAL_PASSWORD`. Password itu wajib diganti: sebelum diganti, semua endpoint admin lain menjawab 403 `password_change_required`. Ganti `JWT_SECRET`, `KEIKO_MASTER_KEY` dan `API_KEY_SECRET` dengan nilai acak (`openssl rand -hex 32`) sebelum produksi. `KEIKO_MASTER_KEY` mengenkripsi kredensial provider dan MCP; kehilangan nilai ini berarti kredensial tersimpan tidak bisa dibaca lagi.

### Keamanan login

- Akun dikunci 15 menit setelah 5 kali gagal login; satu IP dikunci setelah 50 kali. Batasnya bisa diubah di **Settings**. Admin membuka kunci di **People**.
- Password minimal 12 karakter, tidak boleh umum, memuat email, atau mengulang 5 password terakhir.
- Login berhasil, gagal, dan terkunci tercatat di **Audit log** beserta IP.
- Isi `KEIKO_PROXY_SECRET` dengan nilai yang sama di gateway dan dashboard. Tanpa itu, semua login lewat dashboard terhitung dari satu IP, yaitu IP dashboard.
- Di belakang HTTPS, set `KEIKO_COOKIE_SECURE=true`.
- Bila dashboard berada di belakang reverse proxy yang menambahkan `X-Forwarded-For` (Caddy, nginx, Traefik), set `KEIKO_TRUST_PROXY=true` di dashboard agar IP pengguna tercatat dan batas per IP berlaku. Dengan itu port 3000 jangan dibuka langsung ke internet, karena browser bisa memalsukan header tersebut.
- Tanpa `KEIKO_TRUST_PROXY`, dashboard tidak meneruskan `X-Forwarded-For` dari browser. Login lewat dashboard lalu hanya dibatasi per akun, dan audit mencatatnya tanpa IP.
- `PUBLIC_GATEWAY_URL` adalah alamat gateway yang ditampilkan di halaman **Integrations**.

Bila satu-satunya owner terkunci, buka dari database:

```bash
docker compose exec postgres psql -U keiko -c "DELETE FROM login_throttle"
```

## Menjalankan dari source

Kebutuhan: Rust 1.80+, Node 22+ dengan pnpm 10 (`corepack enable`, atau `npm install -g pnpm` di Node 25+ yang tidak lagi membawa corepack), PostgreSQL 14+.

```bash
export DATABASE_URL=postgres://postgres:postgres@localhost:5432/keiko
cargo run --release -p keiko-gateway

cd dashboard
pnpm install
GATEWAY_URL=http://localhost:20128 pnpm dev
```

## Contoh pemakaian

```bash
curl http://localhost:20128/v1/chat/completions \
  -H "Authorization: Bearer sk-9r-..." \
  -H "Content-Type: application/json" \
  -d '{"model":"anthropic/claude-sonnet-4-6","messages":[{"role":"user","content":"Halo"}]}'
```

Nilai `model` bisa `provider/model`, alias, nama combo, atau nama model saja (provider ditebak dari awalan seperti di 9router). Field tambahan `models: [...]` di body memberi fallback ad-hoc gaya OpenRouter.

```python
from openai import OpenAI
client = OpenAI(base_url="http://localhost:20128/v1", api_key="sk-9r-...")
```

Klien Anthropic, Google GenAI, LiteLLM, LangChain, Claude Code dan Codex cukup diarahkan ke base URL gateway; cuplikan lengkap ada di halaman **Integrations** dashboard.

Dokumen OpenAPI ada di `GET /openapi.json` (kompatibel OpenAI) dan `GET /openapi/anthropic.json`, dengan base URL dari `PUBLIC_GATEWAY_URL` bila diatur; halaman **API docs** di dashboard menampilkannya. Akun provider dari 9router bisa dipindahkan lewat **Providers > Import from 9router** dengan file Download Backup dari halaman Profile 9router, tanpa login ulang atau menempel API key lagi. Model bisa dicoba tanpa virtual key di halaman **Playground**, dan token dihitung di **Token calculator**, yang juga punya tab **Budget** untuk melihat berapa token input, cache dan output yang didapat dari sekian dolar di tiap model. Sisa kuota login ChatGPT dan Claude, serta akun yang sedang dijeda, ada di halaman **Account limits**.

## Tes

```bash
TEST_DATABASE_URL=postgres://postgres@127.0.0.1:5432/postgres ./scripts/test.sh
```

Tes integrasi membuat database sementara per tes, menjalankan gateway sungguhan dan upstream tiruan (OpenAI, Anthropic, embeddings, server MCP). Rincian cakupan dan hal yang belum diuji ada di `docs/ARSITEKTUR.md`.

## Konvensi kode

Kode tidak memakai komentar biasa; dokumentasi hanya lewat RustDoc (`///`, `//!`) dan JSDoc (`/** */`). Berkas yang dibuat otomatis oleh tool (`Cargo.lock`, `next-env.d.ts`, `package-lock.json`) dibiarkan apa adanya.

## Lisensi

MIT. Lihat `LICENSE` dan `NOTICE.md` untuk atribusi ke 9router.
