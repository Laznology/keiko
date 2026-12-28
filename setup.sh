#!/bin/sh
set -eu

cd "$(dirname "$0")"

if [ -e .env ]; then
  echo ".env already exists, so nothing was changed."
  echo "Keiko keeps using the secrets in it. Delete it only if this is a fresh install with no data."
  exit 0
fi

secret() {
  if command -v openssl >/dev/null 2>&1; then
    openssl rand -hex 32
  else
    od -An -N32 -tx1 /dev/urandom | tr -d ' \n'
  fi
}

ask() {
  if [ -t 0 ]; then
    printf '%s [%s]: ' "$1" "$2" >&2
    read -r answer || answer=""
    printf '%s' "${answer:-$2}"
  else
    printf '%s' "$2"
  fi
}

dashboard_url=${DASHBOARD_URL:-$(ask "Dashboard address" "http://localhost:3000")}
gateway_url=${PUBLIC_GATEWAY_URL:-$(ask "API address for clients" "http://localhost:20128")}
admin_email=${INITIAL_ADMIN_EMAIL:-$(ask "First admin email" "admin@localhost")}
dashboard_url=${dashboard_url%/}
gateway_url=${gateway_url%/}

case "$dashboard_url" in
  https://*) secure=true ;;
  *) secure=false ;;
esac

admin_password=$(secret | cut -c1-24)

umask 077
cat > .env <<ENV
KEIKO_VERSION=latest
POSTGRES_PASSWORD=$(secret)
JWT_SECRET=$(secret)
KEIKO_MASTER_KEY=$(secret)
API_KEY_SECRET=$(secret)
KEIKO_PROXY_SECRET=$(secret)
INITIAL_ADMIN_EMAIL=$admin_email
INITIAL_PASSWORD=$admin_password
DASHBOARD_URL=$dashboard_url
KEIKO_CORS_ORIGINS=$dashboard_url
PUBLIC_GATEWAY_URL=$gateway_url
KEIKO_COOKIE_SECURE=$secure
KEIKO_TRUST_PROXY=$secure
OIDC_REDIRECT_URL=$gateway_url/admin/api/auth/oidc/callback
KEIKO_LOG_FORMAT=json
RUST_LOG=info
ENV

echo "Created .env. Keep a copy of it with your database backups:"
echo "KEIKO_MASTER_KEY in it is the only way to read the provider keys Keiko saves."
echo
echo "First sign-in: $dashboard_url"
echo "  Email:    $admin_email"
echo "  Password: $admin_password"
echo "Keiko asks you to choose a new password on that first sign-in."
echo
echo "Next: docker compose up -d"
echo "To build the images from source instead: docker compose -f docker-compose.yml -f docker-compose.build.yml up -d --build"
