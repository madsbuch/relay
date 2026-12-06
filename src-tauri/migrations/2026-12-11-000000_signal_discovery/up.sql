-- Which of your contacts' numbers are on Signal, as Signal's contact discovery answered.
-- uuid is NULL for numbers not on Signal (or not findable by number); those are asked
-- again after a while. Kept apart from signal_contacts, which each sync replaces.
CREATE TABLE signal_discovery (
    phone_key TEXT PRIMARY KEY NOT NULL,
    phone TEXT NOT NULL,
    uuid TEXT,
    checked_at BIGINT NOT NULL
);
CREATE INDEX signal_discovery_uuid ON signal_discovery (uuid);
