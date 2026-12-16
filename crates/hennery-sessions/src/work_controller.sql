CREATE TABLE work_runners (
    owner_id TEXT NOT NULL,
    hat_id TEXT NOT NULL,
    project TEXT NOT NULL,
    host_id TEXT NOT NULL,
    agent TEXT NOT NULL,
    cwd TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    revision INTEGER NOT NULL DEFAULT 1,
    concurrency INTEGER NOT NULL CHECK(concurrency BETWEEN 1 AND 8),
    PRIMARY KEY(owner_id,hat_id,project),
    FOREIGN KEY(hat_id,owner_id) REFERENCES hats(id,owner_id) ON DELETE CASCADE
);
CREATE UNIQUE INDEX work_runner_authority ON work_runners(owner_id,hat_id,host_id,agent,cwd) WHERE enabled=1;
CREATE TABLE work_attempts (
    owner_id TEXT NOT NULL,
    ticket_id TEXT NOT NULL REFERENCES work_tickets(id) ON DELETE CASCADE,
    generation INTEGER NOT NULL,
    session_id TEXT NOT NULL UNIQUE,
    host_id TEXT NOT NULL,
    agent TEXT NOT NULL,
    cwd TEXT NOT NULL,
    phase TEXT NOT NULL,
    checkpoint TEXT NOT NULL DEFAULT '',
    question TEXT,
    runtime_pending TEXT,
    next_check INTEGER,
    wait_source TEXT,
    unreachable_since INTEGER,
    stopping_since INTEGER,
    retry_after INTEGER,
    started_at INTEGER NOT NULL DEFAULT (unixepoch()),
    changed_at INTEGER NOT NULL DEFAULT (unixepoch()),
    budget INTEGER NOT NULL,
    effect_pending INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(ticket_id,generation)
);
CREATE UNIQUE INDEX work_single_attempt ON work_attempts(ticket_id) WHERE phase IN ('reserved','starting','running','stopping');
CREATE INDEX work_attempt_reconcile ON work_attempts(owner_id,phase,changed_at);
CREATE TABLE work_session_grants (
    owner_id TEXT NOT NULL,
    hat_id TEXT NOT NULL,
    project TEXT NOT NULL,
    session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
    FOREIGN KEY(owner_id,hat_id,project) REFERENCES work_runners(owner_id,hat_id,project) ON DELETE CASCADE
);
CREATE TABLE work_agent_receipts (
    owner_id TEXT NOT NULL,
    session_id TEXT NOT NULL REFERENCES work_session_grants(session_id) ON DELETE CASCADE,
    request_key TEXT NOT NULL,
    request TEXT NOT NULL,
    response TEXT NOT NULL,
    PRIMARY KEY(session_id,request_key)
);
CREATE TABLE work_stop_verifications (
    owner_id TEXT NOT NULL,
    ticket_id TEXT NOT NULL REFERENCES work_tickets(id) ON DELETE CASCADE,
    request_key TEXT NOT NULL,
    request TEXT NOT NULL,
    response TEXT NOT NULL,
    PRIMARY KEY(owner_id,ticket_id,request_key)
);
-- Arrival order is independent of ticket creation time. A requeued ticket,
-- or one whose prerequisites just cleared, goes behind existing ready work.
CREATE TABLE work_ready_positions (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    owner_id TEXT NOT NULL,
    ticket_id TEXT NOT NULL REFERENCES work_tickets(id) ON DELETE CASCADE,
    UNIQUE(owner_id,ticket_id)
);
CREATE TRIGGER work_ticket_leaves_queue AFTER UPDATE OF status ON work_tickets
WHEN OLD.status='queued' AND NEW.status<>'queued'
BEGIN DELETE FROM work_ready_positions WHERE owner_id=NEW.owner_id AND ticket_id=NEW.id; END;

-- These views are re-evaluated in the admitting transaction at each transition.
CREATE VIEW work_unpaused_tickets AS
WITH RECURSIVE eligible AS (
    SELECT t.id,t.parent_id,t.owner_id FROM work_tickets t WHERE t.status NOT IN ('paused','cancelled')
    AND NOT EXISTS (SELECT 1 FROM native_work_external_stewards e WHERE e.owner_id=t.owner_id AND e.ticket_id=t.id)
    AND NOT EXISTS (SELECT 1 FROM work_ticket_dependencies d JOIN work_tickets dep ON dep.id=d.dependency_id AND dep.owner_id=d.owner_id WHERE d.owner_id=t.owner_id AND d.ticket_id=t.id AND dep.status<>'done')
), runnable(id,owner_id) AS (
    SELECT id,owner_id FROM eligible WHERE parent_id IS NULL
    UNION ALL SELECT t.id,t.owner_id FROM eligible t JOIN runnable p ON p.id=t.parent_id AND p.owner_id=t.owner_id
) SELECT id,owner_id FROM runnable;

CREATE VIEW work_active_assignments AS
SELECT a.owner_id,a.session_id,a.ticket_id,a.generation,t.hat_id,t.project
FROM work_attempts a JOIN work_tickets t ON t.id=a.ticket_id AND t.owner_id=a.owner_id
JOIN work_unpaused_tickets u ON u.id=t.id AND u.owner_id=t.owner_id
JOIN work_runners r ON r.owner_id=t.owner_id AND r.hat_id=t.hat_id AND r.project=t.project
JOIN hosts h ON h.owner_id=r.owner_id AND h.id=r.host_id AND h.revoked_at IS NULL
WHERE r.enabled=1 AND r.host_id=a.host_id AND r.agent=a.agent AND r.cwd=a.cwd
AND t.status='working' AND a.phase IN ('starting','running')
AND NOT EXISTS(SELECT 1 FROM purged_hats p WHERE p.owner_id=t.owner_id AND p.hat_id=t.hat_id);
