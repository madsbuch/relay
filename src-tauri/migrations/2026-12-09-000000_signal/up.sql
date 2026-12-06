-- Signal, indexed for Relay's own views. presage keeps the protocol state and its
-- own copy of messages in signal.sqlite; these tables are what the UI and touch
-- tracking query.

-- thread_key: "c:<ACI uuid>" for a 1:1 chat, "g:<hex group master key>" for a group.
CREATE TABLE signal_messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    thread_key TEXT NOT NULL,
    sender_uuid TEXT NOT NULL,
    direction TEXT NOT NULL,
    status TEXT NOT NULL,
    sent_at BIGINT NOT NULL,
    body TEXT NOT NULL,
    read INTEGER NOT NULL DEFAULT 0,
    UNIQUE (thread_key, sender_uuid, sent_at)
);
CREATE INDEX signal_messages_thread ON signal_messages (thread_key, sent_at);

CREATE TABLE signal_contacts (
    uuid TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    phone TEXT,
    -- Last 7 digits of the number, to match Relay's people.
    phone_key TEXT
);
CREATE INDEX signal_contacts_phone ON signal_contacts (phone_key);

CREATE TABLE signal_groups (
    thread_key TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL
);
