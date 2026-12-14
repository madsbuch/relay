-- Conversations marked "Conversation over": no longer waiting on a reply, until they write
-- again after `dismissed_at` (ms). Keyed like conversation_categories.
CREATE TABLE reply_dismissals (
    conversation_key TEXT PRIMARY KEY NOT NULL,
    dismissed_at BIGINT NOT NULL
);
