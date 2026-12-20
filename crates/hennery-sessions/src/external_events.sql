-- Facts deliberately contain neither destinations nor client credentials.
CREATE TABLE external_event_facts (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    owner_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    source_event_id INTEGER NOT NULL,
    name TEXT NOT NULL,
    event_id TEXT NOT NULL UNIQUE,
    timestamp TEXT NOT NULL,
    data TEXT NOT NULL CHECK(length(data) <= 4096),
    UNIQUE(owner_id,session_id,source_event_id,name),
    FOREIGN KEY(owner_id,session_id) REFERENCES sessions(owner_id,id) ON DELETE CASCADE
);
CREATE INDEX external_event_session_sequence ON external_event_facts(owner_id,session_id,sequence);
