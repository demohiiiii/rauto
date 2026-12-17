ALTER TABLE tx_workflow_templates ADD COLUMN workflow_id TEXT;
ALTER TABLE tx_workflow_templates ADD COLUMN workflow_revision INTEGER NOT NULL DEFAULT 1
    CHECK (workflow_revision BETWEEN 1 AND 9007199254740991);
ALTER TABLE tx_workflow_templates ADD COLUMN publication_json TEXT;

UPDATE tx_workflow_templates SET workflow_id = 'wf_' || lower(hex(randomblob(16)));
CREATE UNIQUE INDEX idx_tx_workflow_id ON tx_workflow_templates(workflow_id);

CREATE TRIGGER assign_workflow_identity AFTER INSERT ON tx_workflow_templates
WHEN NEW.workflow_id IS NULL BEGIN
    UPDATE tx_workflow_templates SET workflow_id = 'wf_' || lower(hex(randomblob(16)))
    WHERE rowid = NEW.rowid;
END;

ALTER TABLE device_credentials ADD COLUMN revision INTEGER NOT NULL DEFAULT 1
    CHECK (revision BETWEEN 1 AND 9007199254740991);
ALTER TABLE inventory_catalog ADD COLUMN credential_catalog_revision INTEGER NOT NULL DEFAULT 0
    CHECK (credential_catalog_revision BETWEEN 0 AND 9007199254740991);

CREATE TRIGGER advance_credential_revision AFTER UPDATE OF name, username, password_ref, enable_password_ref,
    enable_enabled, auth_type, auth_metadata_json ON device_credentials BEGIN
    UPDATE device_credentials SET revision = OLD.revision + 1 WHERE id = NEW.id;
END;

CREATE TABLE workflow_plans (
    plan_id TEXT PRIMARY KEY NOT NULL,
    principal TEXT NOT NULL,
    session_digest BLOB,
    expires_at INTEGER NOT NULL,
    snapshot TEXT,
    request_id TEXT,
    task_id TEXT UNIQUE REFERENCES task_runs(task_id),
    connection_id TEXT,
    total_blocks INTEGER,
    succeeded_blocks INTEGER NOT NULL DEFAULT 0,
    failed_blocks INTEGER NOT NULL DEFAULT 0,
    cancel_requested INTEGER NOT NULL DEFAULT 0 CHECK (cancel_requested IN (0, 1)),
    state TEXT NOT NULL DEFAULT 'preview' CHECK (state IN ('preview','queued','running','finished')),
    UNIQUE (principal, request_id),
    CHECK (state = 'preview' OR (connection_id IS NOT NULL AND total_blocks IS NOT NULL AND total_blocks > 0)),
    CHECK (succeeded_blocks >= 0 AND failed_blocks >= 0 AND succeeded_blocks + failed_blocks <= total_blocks),
    CHECK ((state = 'preview') = (task_id IS NULL)),
    CHECK ((state = 'preview') = (request_id IS NULL)),
    CHECK ((state IN ('preview','queued')) = (snapshot IS NOT NULL))
);
CREATE INDEX workflow_plans_state ON workflow_plans(state, expires_at);

CREATE TRIGGER preserve_workflow_identity BEFORE UPDATE OF workflow_id ON tx_workflow_templates
WHEN OLD.workflow_id IS NOT NULL AND NEW.workflow_id IS NOT OLD.workflow_id BEGIN
    SELECT RAISE(ABORT, 'immutable workflow identity');
END;

CREATE TRIGGER withdraw_edited_workflow AFTER UPDATE OF content, name ON tx_workflow_templates
WHEN OLD.content IS NOT NEW.content OR OLD.name IS NOT NEW.name BEGIN
    UPDATE tx_workflow_templates SET publication_json = NULL, workflow_revision = OLD.workflow_revision + 1
    WHERE rowid = NEW.rowid;
END;
