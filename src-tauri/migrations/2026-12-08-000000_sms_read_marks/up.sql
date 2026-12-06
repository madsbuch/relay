-- When the user last read each SMS conversation in Relay. Android only lets the
-- default SMS app store read state, so Relay keeps its own.
-- address_key: the last 7 digits of the number, or "@" + the lowercased sender name
-- for senders like "PostNord" that have none.
CREATE TABLE sms_read_marks (
    address_key TEXT PRIMARY KEY NOT NULL,
    read_at BIGINT NOT NULL
);
