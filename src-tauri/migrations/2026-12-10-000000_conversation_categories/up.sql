-- Conversations moved by hand between People and Other, by conversation key
-- ("sms:<address key>" or "signal:<thread key>"). Others are classified on the fly.
CREATE TABLE conversation_categories (
    conversation_key TEXT PRIMARY KEY NOT NULL,
    category TEXT NOT NULL
);
