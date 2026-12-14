-- Keys for Messenger's encrypted chats (Relay's own Messenger device): Signal sessions,
-- the other devices' identity keys, Relay's one-time prekeys and group sender keys.
CREATE TABLE messenger_e2ee_keys (
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    value BLOB NOT NULL,
    PRIMARY KEY (kind, name)
);
