CREATE TABLE external_event_subscriptions (
 owner_id TEXT NOT NULL,
 id TEXT NOT NULL,
 grant_id TEXT NOT NULL,
 grant_revision INTEGER NOT NULL,
 identity_hash TEXT NOT NULL,
 session_id TEXT NOT NULL,
 name TEXT NOT NULL,
 key_version INTEGER NOT NULL DEFAULT 1,
 destination BLOB,
 secret BLOB,
 generation INTEGER NOT NULL DEFAULT 1,
 expires_at INTEGER NOT NULL,
 state TEXT NOT NULL CHECK(state IN ('verifying','active','suspended','expired','revoked','overflow','gap')),
 activation_watermark INTEGER NOT NULL,
 scan_watermark INTEGER NOT NULL,
 last_error TEXT,
 last_delivery_at INTEGER,
 PRIMARY KEY(owner_id,id),
 UNIQUE(owner_id,grant_id,identity_hash),
 FOREIGN KEY(owner_id,session_id) REFERENCES sessions(owner_id,id) ON DELETE CASCADE,
 FOREIGN KEY(owner_id,grant_id) REFERENCES external_clients(owner_id,id) ON DELETE CASCADE
);
CREATE TABLE external_event_deliveries (
 owner_id TEXT NOT NULL,
 subscription_id TEXT NOT NULL,
 event_sequence INTEGER NOT NULL REFERENCES external_event_facts(sequence) ON DELETE CASCADE,
 generation INTEGER NOT NULL,
 state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','leased','accepted','failed')),
 attempts INTEGER NOT NULL DEFAULT 0,
 next_attempt_at INTEGER NOT NULL,
 lease_until INTEGER,
 last_error TEXT,
 PRIMARY KEY(owner_id,subscription_id,event_sequence),
 FOREIGN KEY(owner_id,subscription_id) REFERENCES external_event_subscriptions(owner_id,id) ON DELETE CASCADE
);
CREATE INDEX external_event_due ON external_event_deliveries(owner_id,subscription_id,state,event_sequence);
CREATE TRIGGER external_event_revoke AFTER UPDATE OF revoked_at,revision ON external_clients
WHEN NEW.revoked_at IS NOT NULL OR NEW.revision<>OLD.revision
BEGIN
 UPDATE external_event_subscriptions SET state='revoked',destination=NULL,secret=NULL,generation=generation+1
 WHERE owner_id=NEW.owner_id AND grant_id=NEW.id;
END;
CREATE TRIGGER external_event_delete AFTER UPDATE OF lifecycle ON sessions
WHEN NEW.lifecycle='deleted'
BEGIN
 DELETE FROM external_event_subscriptions WHERE owner_id=NEW.owner_id AND session_id=NEW.id;
 DELETE FROM external_event_facts WHERE owner_id=NEW.owner_id AND session_id=NEW.id;
END;
-- A bounded global fence survives unsubscribe/recreation of a deterministic public ID.
CREATE TABLE external_event_generation_counter (
 id INTEGER PRIMARY KEY CHECK(id=1),
 value INTEGER NOT NULL
);
INSERT INTO external_event_generation_counter(id,value) VALUES(1,0);
