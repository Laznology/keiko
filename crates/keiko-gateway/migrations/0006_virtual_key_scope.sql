ALTER TABLE virtual_keys ADD COLUMN scope TEXT NOT NULL DEFAULT 'user' CHECK (scope IN ('user', 'team', 'project', 'organization'));

UPDATE virtual_keys SET scope = CASE
    WHEN project_id IS NOT NULL THEN 'project'
    WHEN team_id IS NOT NULL THEN 'team'
    WHEN owner_user_id IS NULL THEN 'organization'
    ELSE 'user'
END;
