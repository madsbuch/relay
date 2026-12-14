-- WhatsApp, as a linked device, indexed for Relay's own views. whatsapp-rust keeps the
-- protocol state in whatsapp.sqlite; these tables are what the UI and touch tracking query.

-- chat_key: "<number>@s.whatsapp.net" for a 1:1 chat, "<id>@g.us" for a group, and
-- "<lid>@lid" for a 1:1 chat whose number WhatsApp hasn't revealed (yet).
CREATE TABLE whatsapp_chats (
    chat_key TEXT PRIMARY KEY NOT NULL,
    -- WhatsApp's name for the chat: the group's subject, or the contact's name.
    title TEXT NOT NULL DEFAULT '',
    -- The contact's number (+digits) for a 1:1 chat, when known.
    phone TEXT NOT NULL DEFAULT '',
    is_group INTEGER NOT NULL DEFAULT 0
);

-- Every message, yours and theirs. WhatsApp names a message by its chat and id.
CREATE TABLE whatsapp_messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    chat_key TEXT NOT NULL,
    msg_id TEXT NOT NULL,
    -- Who wrote it ("" for you), and the name they go by.
    sender_key TEXT NOT NULL,
    sender_name TEXT NOT NULL,
    direction TEXT NOT NULL,
    sent_at BIGINT NOT NULL,
    body TEXT NOT NULL,
    read INTEGER NOT NULL DEFAULT 0,
    UNIQUE (chat_key, msg_id)
);
CREATE INDEX whatsapp_messages_chat ON whatsapp_messages (chat_key, sent_at);

-- WhatsApp's hidden ids (LIDs) and the numbers behind them, as WhatsApp reveals them.
CREATE TABLE whatsapp_lids (
    lid TEXT PRIMARY KEY NOT NULL,
    phone TEXT NOT NULL
);
