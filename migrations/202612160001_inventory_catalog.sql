CREATE TABLE inventory_catalog (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    instance_id TEXT NOT NULL,
    catalog_epoch TEXT NOT NULL,
    catalog_revision INTEGER NOT NULL CHECK (catalog_revision BETWEEN 0 AND 9007199254740991),
    cursor_key BLOB NOT NULL CHECK (length(cursor_key) = 32)
);

INSERT INTO inventory_catalog VALUES (
    1, 'inst_' || lower(hex(randomblob(16))), 'epoch_' || lower(hex(randomblob(16))),
    0, randomblob(32)
);

ALTER TABLE connections ADD COLUMN connection_id TEXT;
ALTER TABLE connections ADD COLUMN revision INTEGER NOT NULL DEFAULT 1
    CHECK (revision BETWEEN 1 AND 9007199254740991);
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
