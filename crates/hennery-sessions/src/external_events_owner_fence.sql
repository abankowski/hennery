-- Upgrade the deployed global fence without changing existing migration history.
-- Preserve every old lease fence before switching allocation to owner-local values.
ALTER TABLE external_event_generation_counter RENAME TO external_event_global_fence;
CREATE TABLE external_event_generation_counter (
 owner_id TEXT PRIMARY KEY NOT NULL REFERENCES owners(id) ON DELETE CASCADE,
 value INTEGER NOT NULL
);
INSERT INTO external_event_generation_counter(owner_id,value)
 SELECT o.id,MAX(
  (SELECT value FROM external_event_global_fence WHERE id=1),
  COALESCE((SELECT MAX(s.generation) FROM external_event_subscriptions s WHERE s.owner_id=o.id),0),
  COALESCE((SELECT MAX(d.generation) FROM external_event_deliveries d WHERE d.owner_id=o.id),0)
 ) FROM owners o;
DROP TABLE external_event_global_fence;
