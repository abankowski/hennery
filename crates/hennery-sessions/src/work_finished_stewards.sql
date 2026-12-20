-- A finished (done or cancelled) Work ticket no longer stewards an object it
-- once owned. Without this, a ticket linking that object stayed suspended for
-- a handoff the finished ticket could never perform.
DROP VIEW native_work_external_stewards;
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
JOIN work_tickets primary_ticket ON primary_ticket.owner_id=primary_link.owner_id AND primary_ticket.id=primary_link.ticket_id
WHERE l.owns_object=0 AND primary_link.owns_object=1 AND primary_ticket.status NOT IN ('done','cancelled');
