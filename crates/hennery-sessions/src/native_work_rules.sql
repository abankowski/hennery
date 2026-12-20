CREATE TABLE native_work_rules(
    id TEXT NOT NULL, owner_id TEXT NOT NULL, hat_id TEXT NOT NULL,
    version INTEGER NOT NULL, scan_epoch INTEGER NOT NULL DEFAULT 0, config TEXT NOT NULL CHECK(json_valid(config)),
    credential BLOB, key_version INTEGER, starts_at INTEGER NOT NULL,
    last_checked_at INTEGER, last_attempted_at INTEGER, coverage_through INTEGER, issue TEXT, next_check INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(owner_id,hat_id,id),
    FOREIGN KEY(hat_id,owner_id) REFERENCES hats(id,owner_id) ON DELETE CASCADE
);
CREATE TABLE native_work_observations(
    owner_id TEXT NOT NULL, hat_id TEXT NOT NULL, rule TEXT NOT NULL, url TEXT NOT NULL,
    digest TEXT NOT NULL, observed_at INTEGER, ticket_id TEXT REFERENCES work_tickets(id) ON DELETE CASCADE,
    detail TEXT NOT NULL DEFAULT '', steward TEXT, pending INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(owner_id,hat_id,rule,url),
    FOREIGN KEY(owner_id,hat_id,rule) REFERENCES native_work_rules(owner_id,hat_id,id) ON DELETE CASCADE
);
CREATE TABLE native_work_links(
    owner_id TEXT NOT NULL,hat_id TEXT NOT NULL,url TEXT NOT NULL,
    ticket_id TEXT NOT NULL REFERENCES work_tickets(id) ON DELETE CASCADE,
    owns_object INTEGER NOT NULL CHECK(owns_object IN (0,1)),
    PRIMARY KEY(owner_id,hat_id,url,ticket_id),
    FOREIGN KEY(hat_id,owner_id) REFERENCES hats(id,owner_id) ON DELETE CASCADE
);
CREATE INDEX native_work_links_ticket ON native_work_links(owner_id,hat_id,ticket_id);
CREATE TABLE native_work_imports(
    owner_id TEXT NOT NULL,hat_id TEXT NOT NULL,request_key TEXT NOT NULL,digest TEXT NOT NULL,
    ticket_id TEXT NOT NULL REFERENCES work_tickets(id) ON DELETE CASCADE,
    PRIMARY KEY(owner_id,hat_id,request_key)
);

CREATE UNIQUE INDEX native_work_object_steward ON native_work_links(owner_id,hat_id,url) WHERE owns_object=1;
CREATE TABLE native_work_intake_observations(
    owner_id TEXT NOT NULL,hat_id TEXT NOT NULL,url TEXT NOT NULL,steward TEXT,detail TEXT NOT NULL,
    PRIMARY KEY(owner_id,hat_id,url),
    FOREIGN KEY(hat_id,owner_id) REFERENCES hats(id,owner_id) ON DELETE CASCADE
);
CREATE TABLE native_work_source_holds(
    owner_id TEXT NOT NULL,hat_id TEXT NOT NULL,url TEXT NOT NULL,steward TEXT NOT NULL,
    PRIMARY KEY(owner_id,hat_id,url),
    FOREIGN KEY(hat_id,owner_id) REFERENCES hats(id,owner_id) ON DELETE CASCADE
);
CREATE TABLE native_work_handoff_receipts(
    owner_id TEXT NOT NULL,hat_id TEXT NOT NULL,request_key TEXT NOT NULL,digest TEXT NOT NULL,response TEXT NOT NULL CHECK(json_valid(response)),
    PRIMARY KEY(owner_id,hat_id,request_key),
    FOREIGN KEY(hat_id,owner_id) REFERENCES hats(id,owner_id) ON DELETE CASCADE
);
CREATE VIEW native_work_live_stewards AS
    SELECT owner_id,hat_id,url,steward FROM native_work_observations WHERE steward IS NOT NULL
    UNION SELECT owner_id,hat_id,url,steward FROM native_work_intake_observations WHERE steward IS NOT NULL;
CREATE VIEW native_work_external_stewards AS
SELECT DISTINCT l.ticket_id,l.owner_id,l.hat_id,l.url,o.steward
FROM native_work_links l JOIN (
    SELECT owner_id,hat_id,url,steward FROM native_work_live_stewards
    UNION SELECT h.owner_id,h.hat_id,h.url,'Handoff from '||h.steward||' requires confirmation'
        FROM native_work_source_holds h WHERE NOT EXISTS (SELECT 1 FROM native_work_live_stewards s
            WHERE s.owner_id=h.owner_id AND s.hat_id=h.hat_id AND s.url=h.url)
) o USING(owner_id,hat_id,url)
UNION SELECT l.ticket_id,l.owner_id,l.hat_id,l.url,'Work ticket '||primary_link.ticket_id
FROM native_work_links l JOIN native_work_links primary_link USING(owner_id,hat_id,url)
WHERE l.owns_object=0 AND primary_link.owns_object=1;
