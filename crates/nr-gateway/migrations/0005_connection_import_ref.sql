ALTER TABLE provider_connections ADD COLUMN import_ref TEXT;
CREATE UNIQUE INDEX provider_connections_import_ref_idx ON provider_connections (import_ref) WHERE import_ref IS NOT NULL;
