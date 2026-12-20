-- Source objects whose ticket the operator deleted. Rule discovery does not
-- recreate a ticket for them; linking the object explicitly clears the entry.
CREATE TABLE work_deleted_sources (
    owner_id TEXT NOT NULL,
    hat_id TEXT NOT NULL,
    url TEXT NOT NULL,
    deleted_at INTEGER NOT NULL DEFAULT (unixepoch()),
    PRIMARY KEY(owner_id,hat_id,url),
    FOREIGN KEY(hat_id,owner_id) REFERENCES hats(id,owner_id) ON DELETE CASCADE
);
CREATE TRIGGER work_deleted_sources_hat_purge AFTER INSERT ON purged_hats BEGIN
 DELETE FROM work_deleted_sources WHERE owner_id=NEW.owner_id AND hat_id=NEW.hat_id;
END;
