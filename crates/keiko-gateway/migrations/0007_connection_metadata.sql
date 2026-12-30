ALTER TABLE provider_connections ADD COLUMN metadata JSONB NOT NULL DEFAULT '{}'::jsonb;
