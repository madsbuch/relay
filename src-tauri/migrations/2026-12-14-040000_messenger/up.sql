-- Relay's own log of Messenger (Facebook): chats, the names of the people in them, and
-- every message, yours and theirs. A chat is keyed by Messenger's thread id; people by
-- their Facebook id.
CREATE TABLE messenger_threads (
    thread_key TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL DEFAULT '',
    is_group INTEGER NOT NULL DEFAULT 0,
    -- The other person in a 1:1 chat ('' for groups).
    other_user_id TEXT NOT NULL DEFAULT '',
    encrypted INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE messenger_contacts (
    user_id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL DEFAULT ''
);

CREATE TABLE messenger_messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    thread_key TEXT NOT NULL,
    msg_id TEXT NOT NULL,
    sender_id TEXT NOT NULL DEFAULT '',
    direction TEXT NOT NULL,
    sent_at BIGINT NOT NULL,
    body TEXT NOT NULL DEFAULT '',
    read INTEGER NOT NULL DEFAULT 0,
    UNIQUE (thread_key, msg_id)
);

CREATE INDEX messenger_messages_thread ON messenger_messages (thread_key, sent_at);
CREATE INDEX messenger_messages_msg_id ON messenger_messages (msg_id);
