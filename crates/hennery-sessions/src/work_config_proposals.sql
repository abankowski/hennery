CREATE TABLE work_config_session_grants (
  owner_id TEXT NOT NULL,
  session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  PRIMARY KEY(owner_id,session_id)
);
CREATE TABLE work_config_proposals (
  owner_id TEXT NOT NULL,
  hat_id TEXT NOT NULL,
  session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  id TEXT NOT NULL,
  project TEXT NOT NULL,
  kind TEXT NOT NULL CHECK(kind IN ('runner','rule','categories')),
  target_id TEXT,
  config TEXT NOT NULL CHECK(json_valid(config)),
  request_key TEXT NOT NULL,
  request_hash TEXT NOT NULL,
  turn_id TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'pending' CHECK(status IN ('pending','accepted','dismissed')),
  created_at INTEGER NOT NULL DEFAULT (unixepoch()),
  PRIMARY KEY(owner_id,id),
  UNIQUE(owner_id,session_id,request_key),
  FOREIGN KEY(hat_id,owner_id) REFERENCES hats(id,owner_id) ON DELETE CASCADE
);
CREATE INDEX work_config_pending ON work_config_proposals(owner_id,session_id,hat_id,status);
CREATE TRIGGER work_config_hat_purge AFTER INSERT ON purged_hats BEGIN
 DELETE FROM work_config_proposals WHERE owner_id=NEW.owner_id AND hat_id=NEW.hat_id;
END;
