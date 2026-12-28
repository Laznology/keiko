CREATE TABLE provider_state (
    provider_id TEXT PRIMARY KEY,
    enabled BOOLEAN NOT NULL,
    changed_by UUID REFERENCES users(id) ON DELETE SET NULL,
    changed_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

INSERT INTO provider_state (provider_id, enabled, changed_by, changed_at)
SELECT provider_id, false, disabled_by, created_at FROM disabled_providers;

DROP TABLE disabled_providers;
