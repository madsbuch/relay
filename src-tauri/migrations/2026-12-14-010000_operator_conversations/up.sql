-- The operator's conversations, kept: each message as it goes to the model, and what the
-- operator changed in Relay with how to take it back.
CREATE TABLE operator_conversations (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    title TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL
);

CREATE TABLE operator_messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    conversation_id INTEGER NOT NULL REFERENCES operator_conversations(id) ON DELETE CASCADE,
    -- "user", "assistant", "tool", or "note" (told to the model, not shown).
    kind TEXT NOT NULL,
    -- The message as JSON, in the model's chat format.
    payload TEXT NOT NULL,
    at BIGINT NOT NULL
);

CREATE INDEX idx_operator_messages_conversation ON operator_messages(conversation_id, id);

CREATE TABLE operator_actions (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    conversation_id INTEGER NOT NULL REFERENCES operator_conversations(id) ON DELETE CASCADE,
    -- The operator's answer it is listed under.
    message_id INTEGER NOT NULL REFERENCES operator_messages(id) ON DELETE CASCADE,
    label TEXT NOT NULL,
    -- How to take it back, as JSON.
    undo TEXT NOT NULL,
    undone INTEGER NOT NULL DEFAULT 0
);
