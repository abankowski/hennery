CREATE TABLE work_tickets (
    id TEXT PRIMARY KEY,
    owner_id TEXT NOT NULL,
    hat_id TEXT NOT NULL,
    project TEXT NOT NULL,
    parent_id TEXT,
    status TEXT NOT NULL CHECK(status IN ('queued','working','waiting','blocked','paused','done','cancelled')),
    version INTEGER NOT NULL CHECK(version >= 1),
    reviewed_version INTEGER NOT NULL DEFAULT 0 CHECK(reviewed_version BETWEEN 0 AND version),
    body TEXT NOT NULL CHECK(json_valid(body)),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE(id,owner_id,hat_id,project),
    FOREIGN KEY(parent_id,owner_id,hat_id,project) REFERENCES work_tickets(id,owner_id,hat_id,project),
    FOREIGN KEY(hat_id,owner_id) REFERENCES hats(id,owner_id) ON DELETE CASCADE
);
CREATE INDEX work_ticket_list ON work_tickets(owner_id,hat_id,id);
CREATE INDEX work_ticket_parent ON work_tickets(parent_id);
CREATE INDEX work_ticket_dispatch ON work_tickets(owner_id,hat_id,status,updated_at);
CREATE UNIQUE INDEX work_ticket_source ON work_tickets(owner_id,hat_id,json_extract(body,'$.source.url'))
    WHERE json_extract(body,'$.source.url') IS NOT NULL;
CREATE TABLE work_ticket_history (
    owner_id TEXT NOT NULL,
    hat_id TEXT NOT NULL,
    ticket_id TEXT NOT NULL REFERENCES work_tickets(id) ON DELETE CASCADE,
    version INTEGER NOT NULL,
    actor TEXT NOT NULL,
    at INTEGER NOT NULL,
    summary TEXT NOT NULL,
    changes TEXT NOT NULL CHECK(json_valid(changes)),
    PRIMARY KEY(ticket_id,version)
);
CREATE TABLE work_ticket_receipts (
    owner_id TEXT NOT NULL,
    hat_id TEXT NOT NULL,
    actor TEXT NOT NULL,
    request_key TEXT NOT NULL,
    digest TEXT NOT NULL,
    ticket_id TEXT NOT NULL REFERENCES work_tickets(id) ON DELETE CASCADE,
    response TEXT NOT NULL CHECK(json_valid(response)),
    PRIMARY KEY(owner_id,hat_id,actor,request_key)
);
CREATE TABLE work_ticket_categories (
    owner_id TEXT NOT NULL,
    hat_id TEXT NOT NULL,
    project TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('label','milestone')),
    name TEXT NOT NULL,
    PRIMARY KEY(owner_id,hat_id,project,kind,name),
    FOREIGN KEY(hat_id,owner_id) REFERENCES hats(id,owner_id) ON DELETE CASCADE
);
CREATE TABLE work_category_receipts (
    owner_id TEXT NOT NULL,
    hat_id TEXT NOT NULL,
    request_key TEXT NOT NULL,
    digest TEXT NOT NULL,
    PRIMARY KEY(owner_id,hat_id,request_key),
    FOREIGN KEY(hat_id,owner_id) REFERENCES hats(id,owner_id) ON DELETE CASCADE
);
CREATE TABLE work_ticket_dependencies (
    owner_id TEXT NOT NULL,
    hat_id TEXT NOT NULL,
    ticket_id TEXT NOT NULL REFERENCES work_tickets(id) ON DELETE CASCADE,
    dependency_id TEXT NOT NULL REFERENCES work_tickets(id) ON DELETE CASCADE,
    CHECK(ticket_id <> dependency_id),
    PRIMARY KEY(ticket_id,dependency_id)
);
CREATE INDEX work_dependent ON work_ticket_dependencies(dependency_id);
-- The direction always points to the work required for completion.
CREATE VIEW work_prerequisites AS
SELECT owner_id,hat_id,parent_id AS ticket_id,id AS dependency_id FROM work_tickets WHERE parent_id IS NOT NULL
UNION ALL SELECT owner_id,hat_id,ticket_id,dependency_id FROM work_ticket_dependencies;
-- Current attention only. A later transition supersedes a queued notification.
CREATE TABLE work_ticket_notices(
    owner_id TEXT NOT NULL,
    ticket_id TEXT PRIMARY KEY REFERENCES work_tickets(id) ON DELETE CASCADE,
    version INTEGER NOT NULL,
    projected INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX work_ticket_notices_due ON work_ticket_notices(ticket_id) WHERE projected=0;
