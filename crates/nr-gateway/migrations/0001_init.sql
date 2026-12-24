CREATE TABLE organizations (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE users (
    id UUID PRIMARY KEY,
    org_id UUID NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    email TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL DEFAULT '',
    password_hash TEXT,
    role TEXT NOT NULL DEFAULT 'member' CHECK (role IN ('owner', 'admin', 'member', 'viewer')),
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'disabled')),
    auth_provider TEXT NOT NULL DEFAULT 'password',
    sso_subject TEXT,
    must_change_password BOOLEAN NOT NULL DEFAULT false,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_login_at TIMESTAMPTZ
);

CREATE TABLE teams (
    id UUID PRIMARY KEY,
    org_id UUID NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (org_id, name)
);

CREATE TABLE team_members (
    team_id UUID NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    role TEXT NOT NULL DEFAULT 'member' CHECK (role IN ('lead', 'member')),
    PRIMARY KEY (team_id, user_id)
);

CREATE TABLE projects (
    id UUID PRIMARY KEY,
    org_id UUID NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    team_id UUID REFERENCES teams(id) ON DELETE SET NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (org_id, name)
);

CREATE TABLE virtual_keys (
    id UUID PRIMARY KEY,
    org_id UUID NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    key_prefix TEXT NOT NULL,
    key_hash TEXT NOT NULL UNIQUE,
    owner_user_id UUID REFERENCES users(id) ON DELETE SET NULL,
    team_id UUID REFERENCES teams(id) ON DELETE SET NULL,
    project_id UUID REFERENCES projects(id) ON DELETE SET NULL,
    allowed_models TEXT[] NOT NULL DEFAULT '{}',
    blocked_models TEXT[] NOT NULL DEFAULT '{}',
    allowed_mcp_tools TEXT[] NOT NULL DEFAULT '{}',
    rpm_limit INTEGER,
    tpm_limit INTEGER,
    expires_at TIMESTAMPTZ,
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'revoked')),
    metadata JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_used_at TIMESTAMPTZ
);

CREATE TABLE budgets (
    id UUID PRIMARY KEY,
    org_id UUID NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    name TEXT NOT NULL DEFAULT '',
    scope_type TEXT NOT NULL CHECK (scope_type IN ('org', 'team', 'project', 'user', 'key', 'model')),
    scope_id TEXT NOT NULL,
    model_pattern TEXT,
    period TEXT NOT NULL CHECK (period IN ('daily', 'weekly', 'monthly', 'total')),
    limit_micros BIGINT NOT NULL CHECK (limit_micros >= 0),
    soft_limit_pct INTEGER NOT NULL DEFAULT 80 CHECK (soft_limit_pct BETWEEN 1 AND 100),
    action TEXT NOT NULL DEFAULT 'block' CHECK (action IN ('block', 'alert')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX budgets_scope_idx ON budgets (scope_type, scope_id);

CREATE TABLE budget_spend (
    budget_id UUID NOT NULL REFERENCES budgets(id) ON DELETE CASCADE,
    period_start TIMESTAMPTZ NOT NULL,
    spent_micros BIGINT NOT NULL DEFAULT 0,
    request_count BIGINT NOT NULL DEFAULT 0,
    alerted BOOLEAN NOT NULL DEFAULT false,
    PRIMARY KEY (budget_id, period_start)
);

CREATE TABLE provider_nodes (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    format TEXT NOT NULL CHECK (format IN ('openai', 'claude', 'gemini', 'openai-responses', 'ollama')),
    base_url TEXT NOT NULL,
    headers JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE provider_connections (
    id UUID PRIMARY KEY,
    provider_id TEXT NOT NULL,
    name TEXT NOT NULL,
    auth_type TEXT NOT NULL DEFAULT 'apikey' CHECK (auth_type IN ('apikey', 'oauth', 'none')),
    secret_enc TEXT,
    refresh_token_enc TEXT,
    token_expires_at TIMESTAMPTZ,
    oauth_token_url TEXT,
    oauth_client_id TEXT,
    base_url_override TEXT,
    extra_headers JSONB NOT NULL DEFAULT '{}'::jsonb,
    proxy_url TEXT,
    priority INTEGER NOT NULL DEFAULT 100,
    is_active BOOLEAN NOT NULL DEFAULT true,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX provider_connections_provider_idx ON provider_connections (provider_id);

CREATE TABLE custom_models (
    provider_id TEXT NOT NULL,
    model_id TEXT NOT NULL,
    display_name TEXT NOT NULL DEFAULT '',
    kind TEXT NOT NULL DEFAULT 'llm',
    context_window BIGINT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (provider_id, model_id)
);

CREATE TABLE pricing_overrides (
    provider_id TEXT NOT NULL,
    model_id TEXT NOT NULL,
    input DOUBLE PRECISION NOT NULL DEFAULT 0,
    output DOUBLE PRECISION NOT NULL DEFAULT 0,
    cached DOUBLE PRECISION NOT NULL DEFAULT 0,
    reasoning DOUBLE PRECISION NOT NULL DEFAULT 0,
    cache_creation DOUBLE PRECISION NOT NULL DEFAULT 0,
    PRIMARY KEY (provider_id, model_id)
);

CREATE TABLE disabled_models (
    provider_id TEXT NOT NULL,
    model_id TEXT NOT NULL,
    PRIMARY KEY (provider_id, model_id)
);

CREATE TABLE model_aliases (
    alias TEXT PRIMARY KEY,
    target TEXT NOT NULL
);

CREATE TABLE combos (
    name TEXT PRIMARY KEY,
    strategy TEXT NOT NULL DEFAULT 'fallback',
    models TEXT[] NOT NULL,
    config JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    value JSONB NOT NULL
);

CREATE TABLE request_logs (
    id UUID PRIMARY KEY,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    trace_id TEXT,
    org_id UUID,
    key_id UUID,
    user_id UUID,
    team_id UUID,
    project_id UUID,
    endpoint TEXT NOT NULL,
    client_format TEXT NOT NULL,
    requested_model TEXT,
    provider TEXT,
    model TEXT,
    connection_id UUID,
    combo TEXT,
    stream BOOLEAN NOT NULL DEFAULT false,
    status_code INTEGER NOT NULL,
    error TEXT,
    input_tokens BIGINT NOT NULL DEFAULT 0,
    output_tokens BIGINT NOT NULL DEFAULT 0,
    cache_read_tokens BIGINT NOT NULL DEFAULT 0,
    cache_write_tokens BIGINT NOT NULL DEFAULT 0,
    reasoning_tokens BIGINT NOT NULL DEFAULT 0,
    cost_micros BIGINT NOT NULL DEFAULT 0,
    latency_ms BIGINT NOT NULL DEFAULT 0,
    ttft_ms BIGINT,
    upstream_latency_ms BIGINT,
    attempts JSONB NOT NULL DEFAULT '[]'::jsonb,
    request_headers JSONB NOT NULL DEFAULT '{}'::jsonb,
    request_body JSONB,
    request_body_raw TEXT,
    response_body TEXT,
    response_truncated BOOLEAN NOT NULL DEFAULT false,
    client_ip TEXT,
    user_agent TEXT
);
CREATE INDEX request_logs_created_idx ON request_logs (created_at DESC);
CREATE INDEX request_logs_key_idx ON request_logs (key_id, created_at DESC);
CREATE INDEX request_logs_model_idx ON request_logs (model, created_at DESC);

CREATE TABLE mcp_servers (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL UNIQUE CHECK (name ~ '^[a-z0-9][a-z0-9_-]{0,31}$'),
    transport TEXT NOT NULL CHECK (transport IN ('http', 'stdio')),
    url TEXT,
    command TEXT,
    args TEXT[] NOT NULL DEFAULT '{}',
    env_enc TEXT,
    headers_enc TEXT,
    denied_tools TEXT[] NOT NULL DEFAULT '{}',
    enabled BOOLEAN NOT NULL DEFAULT true,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE mcp_call_logs (
    id UUID PRIMARY KEY,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    trace_id TEXT,
    key_id UUID,
    server TEXT NOT NULL,
    tool TEXT NOT NULL,
    status TEXT NOT NULL,
    latency_ms BIGINT NOT NULL,
    arguments JSONB,
    error TEXT
);
CREATE INDEX mcp_call_logs_created_idx ON mcp_call_logs (created_at DESC);

CREATE TABLE audit_logs (
    id UUID PRIMARY KEY,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    actor_user_id UUID,
    action TEXT NOT NULL,
    target TEXT NOT NULL DEFAULT '',
    details JSONB NOT NULL DEFAULT '{}'::jsonb,
    ip TEXT
);
CREATE INDEX audit_logs_created_idx ON audit_logs (created_at DESC);
