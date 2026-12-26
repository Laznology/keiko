CREATE TABLE disabled_providers (
    provider_id TEXT PRIMARY KEY,
    disabled_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
