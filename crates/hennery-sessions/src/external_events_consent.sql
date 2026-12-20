-- Existing grants stay unable to subscribe until the operator explicitly consents.
ALTER TABLE external_clients ADD COLUMN read_events INTEGER NOT NULL DEFAULT 0 CHECK(read_events IN (0,1));
