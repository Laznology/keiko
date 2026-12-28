# Deploy Keiko di server

Panduan ini memasang Keiko dari image siap pakai di GitHub Container Registry, tanpa build dari source. Satu server, tiga container: Postgres, gateway dan dashboard.

## 1. Yang dibutuhkan

- Server Linux x86_64 (amd64) dengan Docker Engine dan plugin `docker compose`. Image hanya dibuat untuk amd64; untuk server ARM, pakai build dari source (bagian 10).
- RAM 1 GB atau lebih.
- Untuk HTTPS: dua subdomain yang mengarah ke server, misalnya `keiko.example.com` untuk dashboard dan `api.keiko.example.com` untuk API, plus Caddy di server yang sama.

## 2. Deploy

```bash
git clone https://github.com/Laznology/keiko.git
cd keiko
sh setup.sh
docker compose up -d
docker compose ps
```

`setup.sh` menanyakan alamat dashboard, alamat API untuk klien, dan email admin pertama, lalu membuat `.env` berisi password database, `JWT_SECRET`, `KEIKO_MASTER_KEY`, `API_KEY_SECRET`, `KEIKO_PROXY_SECRET` dan password admin pertama, semuanya acak. Skrip ini tidak pernah menimpa `.env` yang sudah ada. Jalankan tanpa terminal interaktif dengan variabel, misalnya:

```bash
DASHBOARD_URL=https://keiko.example.com PUBLIC_GATEWAY_URL=https://api.keiko.example.com INITIAL_ADMIN_EMAIL=you@example.com sh setup.sh
```

Kalau alamat dashboard diawali `https://`, `KEIKO_COOKIE_SECURE` dan `KEIKO_TRUST_PROXY` otomatis `true`.

Semua service siap ketika `docker compose ps` menunjukkan `healthy`. Port gateway (20128) dan dashboard (3000) hanya dibuka di `127.0.0.1`, jadi dari luar server keduanya hanya bisa dicapai lewat reverse proxy.

## 3. Login pertama

Buka alamat dashboard, lalu masuk dengan email dan password yang dicetak `setup.sh` (juga tersimpan di `.env` sebagai `INITIAL_PASSWORD`). Keiko langsung meminta password baru; sebelum diganti, halaman admin lain belum bisa dipakai.

## 4. HTTPS dengan Caddy

`Caddyfile`:

```caddy
keiko.example.com {
	reverse_proxy 127.0.0.1:3000
}

api.keiko.example.com {
	reverse_proxy 127.0.0.1:20128 {
		flush_interval -1
	}
}
```

`flush_interval -1` membuat jawaban streaming langsung sampai ke klien. Lalu `sudo systemctl reload caddy`.

Isi `.env` yang harus sesuai dengan domain:

| Variabel | Nilai |
|---|---|
| `DASHBOARD_URL` | `https://keiko.example.com` |
| `KEIKO_CORS_ORIGINS` | `https://keiko.example.com` |
| `PUBLIC_GATEWAY_URL` | `https://api.keiko.example.com` (ditampilkan di API docs dan Playground) |
| `OIDC_REDIRECT_URL` | `https://api.keiko.example.com/admin/api/auth/oidc/callback` (hanya bila memakai SSO) |
| `KEIKO_COOKIE_SECURE` | `true`, karena cookie sesi hanya dikirim lewat HTTPS |
| `KEIKO_TRUST_PROXY` | `true`, supaya IP asli dari Caddy dipakai untuk batas login dan audit |

`KEIKO_TRUST_PROXY=true` hanya aman kalau dashboard tidak bisa diakses langsung tanpa Caddy, seperti di compose ini. Kalau Caddy berjalan di container lain atau server lain, isi `KEIKO_BIND` dengan alamat yang bisa dicapai Caddy (misalnya IP jaringan privat) dan tutup port 3000 dan 20128 dari internet dengan firewall.

Setelah mengubah `.env`, terapkan dengan `docker compose up -d`.

Tanpa domain, Keiko tetap bisa dicoba lewat tunnel SSH: `ssh -L 3000:127.0.0.1:3000 -L 20128:127.0.0.1:20128 user@server`, lalu buka `http://localhost:3000`.

## 5. Kalau image tidak bisa diunduh

Paket baru di GitHub Container Registry bisa berstatus private. Bila `docker compose pull` menjawab `denied` atau `unauthorized`, pilih salah satu:

- Jadikan paketnya public: di GitHub, buka profil > Packages > `keiko-gateway` > Package settings > Change visibility > Public, lalu ulangi untuk `keiko-dashboard`.
- Atau login di server dengan token GitHub yang punya izin `read:packages`: `echo TOKEN | docker login ghcr.io -u Laznology --password-stdin`.

## 6. Versi dan update

`KEIKO_VERSION` di `.env` memilih versi image:

| Nilai | Isi |
|---|---|
| `latest` | Commit terbaru di `main` |
| `0.2.0` | Rilis dari tag `v0.2.0` |
| `0.2` | Rilis terbaru di seri 0.2 |
| `sha-1a2b3c4` | Satu commit tertentu |

Update ke versi yang dipilih:

```bash
docker compose pull
docker compose up -d
```

Gateway menjalankan migrasi database sendiri saat start. Buat backup (bagian 8) sebelum update.

## 7. Rollback

Isi `KEIKO_VERSION` dengan versi sebelumnya, misalnya `sha-` dari commit lama, lalu `docker compose up -d`. Migrasi database tidak ikut mundur. Kalau versi lama tidak mau start setelah migrasi baru, pulihkan backup yang dibuat sebelum update.

## 8. Backup dan restore

Backup database:

```bash
docker compose exec -T postgres pg_dump -U keiko -Fc keiko > keiko-$(date +%F).dump
```

Simpan file `.env` bersama setiap backup. `KEIKO_MASTER_KEY` di dalamnya satu-satunya kunci untuk membaca API key, login provider dan kredensial MCP yang tersimpan. Database tanpa `.env` yang cocok tetap bisa dipulihkan, tapi semua akun provider harus dihubungkan ulang.

Restore ke instalasi yang memakai `.env` yang sama:

```bash
docker compose stop gateway dashboard
docker compose exec -T postgres pg_restore -U keiko -d keiko --clean --if-exists < keiko-2026-12-28.dump
docker compose up -d
```

## 9. Masalah umum

- **`env file .env not found`:** `.env` belum ada di akar repo. Jalankan `sh setup.sh`.
- **Login berhasil tapi langsung kembali ke halaman login:** `KEIKO_COOKIE_SECURE=true` sementara dashboard dibuka lewat `http://`. Pakai HTTPS, atau isi `false` untuk percobaan lokal.
- **Dashboard tidak bisa menghubungi gateway:** lihat `docker compose logs gateway`. Penyebab tersering: database belum siap atau `.env` diubah tanpa `docker compose up -d`.
- **Akun provider tidak bisa dipakai setelah pindah server:** `KEIKO_MASTER_KEY` berbeda dari server lama. Pakai `.env` lama.
- **Terkunci setelah salah password berkali-kali:** `docker compose exec postgres psql -U keiko -d keiko -c "DELETE FROM login_throttle"`.

## 10. Build dari source

`docker-compose.build.yml` menambahkan build dari source di atas `docker-compose.yml`, dengan `.env`, database dan volume yang sama. Pakai ini untuk server ARM atau untuk mencoba perubahan kode:

```bash
docker compose -f docker-compose.yml -f docker-compose.build.yml up -d --build
```

## 10a. Pindah dari nama lama (`ninerouter`, `NR_*`)

Sejak Keiko memakai namanya sendiri, nama proyek compose, user dan database menjadi `keiko`, dan variabel `NR_*` menjadi `KEIKO_*` (`NR_BIND` menjadi `KEIKO_LISTEN`). Instalasi lama memakai proyek `ninerouter-rs` dan database `ninerouter`, jadi `docker compose up` dengan file baru akan membuat database baru yang kosong. Gateway menolak start selama `.env` masih berisi nama `NR_*`, supaya tidak berjalan dengan kunci default dan tidak bisa membaca akun provider yang tersimpan.

Pindahkan datanya sekali:

```bash
cd keiko
git pull
docker compose -p ninerouter-rs exec -T postgres pg_dump -U ninerouter -Fc ninerouter > keiko-pindah.dump
docker compose -p ninerouter-rs down
sed -i -e 's/^NR_BIND=/KEIKO_LISTEN=/' -e 's/^NR_/KEIKO_/' -e 's#^DATABASE_URL=.*#DATABASE_URL=postgres://keiko:keiko@postgres:5432/keiko#' .env
docker compose pull
docker compose up -d postgres
docker compose exec -T postgres pg_restore -U keiko -d keiko --no-owner --no-acl < keiko-pindah.dump
docker compose up -d
```

Nilai `KEIKO_MASTER_KEY` harus tetap sama dengan `NR_MASTER_KEY` lama; perintah `sed` di atas hanya mengganti namanya. Setelah semua akun dan request lama terlihat di dashboard, volume lama boleh dihapus dengan `docker volume rm ninerouter-rs_pgdata`. Semua orang perlu login ulang karena nama cookie sesi ikut berganti.

## 11. Cara image dibuat

Workflow `.github/workflows/docker.yml` membangun `ghcr.io/laznology/keiko-gateway` dan `ghcr.io/laznology/keiko-dashboard` untuk linux/amd64:

- Push ke `main`: tag `latest`, `main` dan `sha-...`.
- Tag `v*` (misalnya `git tag v0.2.0 && git push origin v0.2.0`): tag `0.2.0` dan `0.2`.
- Pull request: image dibangun untuk diperiksa, tidak diunggah.

Login ke registry memakai `GITHUB_TOKEN` milik workflow dengan izin `packages: write`, dan layer disimpan di cache GitHub Actions supaya build berikutnya lebih cepat. Image ARM tidak dibuat karena build Rust lewat emulasi sangat lama; tambahkan `linux/arm64` di `platforms` bila perlu.
