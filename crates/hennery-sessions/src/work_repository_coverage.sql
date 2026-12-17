ALTER TABLE native_work_rules ADD COLUMN repository_coverage TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(repository_coverage));

-- A rule-wide outage invalidates every observation. A partial GitHub scan has a
-- separate result for each repository, so unrelated tickets retain authority.
CREATE VIEW native_work_object_coverage AS
SELECT o.owner_id, o.hat_id, o.rule, o.url, r.last_checked_at, r.next_check,
       CASE WHEN json_extract(r.config,'$.observer_host_id') IS NOT NULL AND NOT EXISTS(
           SELECT 1 FROM hosts h WHERE h.owner_id=o.owner_id AND h.default_hat_id=o.hat_id
             AND h.id=json_extract(r.config,'$.observer_host_id') AND h.revoked_at IS NULL
       ) THEN 'Observer host is unavailable for this hat.'
       WHEN c.key IS NULL THEN r.issue ELSE json_extract(c.value,'$.issue') END AS issue,
       coalesce(json_extract(c.value,'$.through'), r.coverage_through, r.starts_at) AS through
FROM native_work_observations o JOIN native_work_rules r
  ON r.owner_id=o.owner_id AND r.hat_id=o.hat_id AND r.id=o.rule
LEFT JOIN json_each(r.repository_coverage) c
  ON substr(o.url,1,length('https://github.com/' || c.key || '/')) = 'https://github.com/' || c.key || '/';
