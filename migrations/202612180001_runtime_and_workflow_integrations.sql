ALTER TABLE connections DROP COLUMN template_dir;

CREATE TABLE netfact_sinks (
    id TEXT PRIMARY KEY,
    config_json TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    registration_id TEXT NOT NULL,
    session_id TEXT,
    agent_id TEXT,
    session_bytes BLOB,
    reason TEXT,
    retry_at_ms INTEGER NOT NULL DEFAULT 0,
    last_ack_at_ms INTEGER,
    last_published_at_ms INTEGER
);

CREATE TABLE netfact_bindings (
    sink_id TEXT NOT NULL REFERENCES netfact_sinks(id),
    connection_name TEXT NOT NULL,
    kind TEXT NOT NULL,
    config_json TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    PRIMARY KEY (sink_id, connection_name, kind)
);

CREATE UNIQUE INDEX netfact_binding_writer
ON netfact_bindings(sink_id, json_extract(config_json, '$.device_id'), kind)
WHERE enabled = 1;

CREATE TABLE netfact_sequences (
    sink_id TEXT NOT NULL REFERENCES netfact_sinks(id),
    session_id TEXT NOT NULL,
    device_id TEXT NOT NULL,
    sequence INTEGER NOT NULL CHECK(sequence > 0),
    PRIMARY KEY (sink_id, session_id, device_id)
);

CREATE TABLE netfact_outbox (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    sink_id TEXT NOT NULL REFERENCES netfact_sinks(id),
    device_id TEXT NOT NULL,
    snapshot_id TEXT NOT NULL,
    capture_json TEXT,
    report_id TEXT,
    report_bytes BLOB,
    report_digest TEXT,
    source_session_id TEXT NOT NULL,
    sequence INTEGER,
    receipt_id TEXT,
    status TEXT NOT NULL CHECK(status IN ('captured','ready','accepted','published','quarantined','failed','rejected','blocked')),
    accounted_bytes INTEGER NOT NULL CHECK(accounted_bytes >= 0),
    attempts INTEGER NOT NULL DEFAULT 0,
    reason TEXT,
    state_seq TEXT,
    disposition TEXT,
    retry_at_ms INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    UNIQUE(sink_id, snapshot_id),
    UNIQUE(sink_id, report_id)
);

CREATE INDEX netfact_outbox_schedule
ON netfact_outbox(sink_id, status, retry_at_ms, id);

CREATE TABLE netfact_binding_rules (
    sink_id TEXT NOT NULL REFERENCES netfact_sinks(id),
    id TEXT NOT NULL,
    kind TEXT NOT NULL,
    config_json TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    PRIMARY KEY (sink_id, id)
);

CREATE INDEX netfact_binding_rule_selection
ON netfact_binding_rules(sink_id, kind, enabled);

CREATE TABLE netfact_normalizers (
    id TEXT NOT NULL,
    version TEXT NOT NULL,
    definition_json TEXT NOT NULL,
    PRIMARY KEY(id, version)
);

CREATE TABLE netfact_normalizer_bindings (
    profile TEXT NOT NULL,
    format TEXT NOT NULL,
    normalizer_id TEXT NOT NULL,
    version TEXT NOT NULL,
    PRIMARY KEY(profile, format),
    FOREIGN KEY(normalizer_id, version) REFERENCES netfact_normalizers(id, version)
);

CREATE TABLE timers (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    cron_expression TEXT NOT NULL,
    timezone TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

ALTER TABLE schedules ADD COLUMN timer_id TEXT REFERENCES timers(id) ON DELETE RESTRICT;
ALTER TABLE schedules ADD COLUMN owner_key TEXT;
CREATE UNIQUE INDEX idx_schedules_owner ON schedules(owner_key) WHERE owner_key IS NOT NULL;
CREATE INDEX idx_schedules_timer ON schedules(timer_id);

CREATE TRIGGER detach_deleted_netfact_binding AFTER DELETE ON netfact_bindings BEGIN
    UPDATE schedule_runs SET status='skipped',skip_reason='binding removed',completed_at_ms=CAST(strftime('%s','now') AS INTEGER)*1000
    WHERE status='queued' AND schedule_id IN (SELECT id FROM schedules WHERE owner_key=json_array('device',OLD.sink_id,OLD.connection_name,OLD.kind));
    UPDATE schedules SET enabled=0,timer_id=NULL,next_run_at_ms=NULL
    WHERE owner_key=json_array('device',OLD.sink_id,OLD.connection_name,OLD.kind);
END;

CREATE TRIGGER detach_deleted_netfact_rule AFTER DELETE ON netfact_binding_rules BEGIN
    UPDATE schedule_runs SET status='skipped',skip_reason='binding rule removed',completed_at_ms=CAST(strftime('%s','now') AS INTEGER)*1000
    WHERE status='queued' AND schedule_id IN (SELECT id FROM schedules WHERE owner_key=json_array('rule',OLD.sink_id,OLD.id));
    UPDATE schedules SET enabled=0,timer_id=NULL,next_run_at_ms=NULL
    WHERE owner_key=json_array('rule',OLD.sink_id,OLD.id);
END;

CREATE TRIGGER detach_deleted_collection_device AFTER DELETE ON connections BEGIN
    UPDATE schedule_runs SET status='skipped',skip_reason='device removed',completed_at_ms=CAST(strftime('%s','now') AS INTEGER)*1000
    WHERE status='queued' AND schedule_id IN (SELECT id FROM schedules WHERE json_extract(owner_key,'$[0]')='device' AND json_extract(owner_key,'$[2]')=OLD.name);
    UPDATE schedules SET enabled=0,timer_id=NULL,next_run_at_ms=NULL
    WHERE json_extract(owner_key,'$[0]')='device' AND json_extract(owner_key,'$[2]')=OLD.name;
    UPDATE netfact_bindings SET enabled=0,config_json=json_set(json_remove(config_json,'$.timer_id'),'$.enabled',json('false')) WHERE connection_name=OLD.name;
END;

CREATE TABLE netfact_scheduled_deliveries (
    run_id TEXT NOT NULL REFERENCES schedule_runs(id) ON DELETE CASCADE,
    connection_name TEXT NOT NULL,
    kind TEXT NOT NULL,
    sink_id TEXT NOT NULL REFERENCES netfact_sinks(id),
    delivery_id INTEGER NOT NULL,
    PRIMARY KEY (run_id, connection_name, kind, sink_id)
);

CREATE TABLE netfact_delivery_recoveries (
    id INTEGER PRIMARY KEY,
    sink_id TEXT NOT NULL REFERENCES netfact_sinks(id),
    delivery_id INTEGER NOT NULL,
    action TEXT NOT NULL CHECK(action IN ('retry','discard')),
    blocked_reason TEXT,
    operator_reason TEXT,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE inventory_catalog (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    instance_id TEXT NOT NULL,
    catalog_epoch TEXT NOT NULL,
    catalog_revision INTEGER NOT NULL CHECK (catalog_revision BETWEEN 0 AND 9007199254740991),
    cursor_key BLOB NOT NULL CHECK (length(cursor_key) = 32),
    credential_catalog_revision INTEGER NOT NULL DEFAULT 0
        CHECK (credential_catalog_revision BETWEEN 0 AND 9007199254740991)
);

INSERT INTO inventory_catalog (singleton, instance_id, catalog_epoch, catalog_revision, cursor_key) VALUES (
    1, 'inst_' || lower(hex(randomblob(16))), 'epoch_' || lower(hex(randomblob(16))),
    0, randomblob(32)
);

ALTER TABLE connections ADD COLUMN connection_id TEXT;
ALTER TABLE connections ADD COLUMN revision INTEGER NOT NULL DEFAULT 1
    CHECK (revision BETWEEN 1 AND 9007199254740991);
ALTER TABLE connections ADD COLUMN serial_number TEXT;
UPDATE connections SET connection_id = 'conn_' || lower(hex(randomblob(16)));
CREATE UNIQUE INDEX idx_connections_id ON connections(connection_id);

CREATE TRIGGER assign_connection_identity AFTER INSERT ON connections
WHEN NEW.connection_id IS NULL BEGIN
    UPDATE connections SET connection_id = 'conn_' || lower(hex(randomblob(16)))
    WHERE rowid = NEW.rowid;
END;

CREATE TRIGGER preserve_connection_identity BEFORE UPDATE OF connection_id ON connections
WHEN OLD.connection_id IS NOT NULL AND NEW.connection_id IS NOT OLD.connection_id BEGIN
    SELECT RAISE(ABORT, 'immutable connection identity');
END;

ALTER TABLE device_credentials ADD COLUMN revision INTEGER NOT NULL DEFAULT 1
    CHECK (revision BETWEEN 1 AND 9007199254740991);

CREATE TRIGGER advance_credential_revision AFTER UPDATE OF name, username, password_ref, enable_password_ref,
    enable_enabled, auth_type, auth_metadata_json ON device_credentials BEGIN
    UPDATE device_credentials SET revision = OLD.revision + 1 WHERE id = NEW.id;
END;

ALTER TABLE device_discovery_results ADD COLUMN serial_number TEXT;

CREATE TABLE master_key_verification (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    ciphertext TEXT NOT NULL
);
