CREATE TABLE people (
    lookup_key TEXT PRIMARY KEY NOT NULL,
    display_name TEXT NOT NULL,
    given_name TEXT,
    family_name TEXT,
    company TEXT,
    job_title TEXT,
    phones_json TEXT NOT NULL DEFAULT '[]',
    emails_json TEXT NOT NULL DEFAULT '[]',
    device_note TEXT NOT NULL DEFAULT '',
    personal_note TEXT NOT NULL DEFAULT '',
    starred INTEGER NOT NULL DEFAULT 0,
    checkin_days INTEGER,
    last_touch_at BIGINT,
    last_touch_channel TEXT,
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
);

CREATE TABLE tags (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    name TEXT NOT NULL UNIQUE
);

CREATE TABLE person_tags (
    lookup_key TEXT NOT NULL REFERENCES people(lookup_key) ON DELETE CASCADE,
    tag_id INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (lookup_key, tag_id)
);

CREATE TABLE touchpoints (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    lookup_key TEXT NOT NULL REFERENCES people(lookup_key) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    body TEXT NOT NULL,
    at BIGINT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
);

CREATE INDEX idx_touchpoints_lookup ON touchpoints(lookup_key, at DESC);

CREATE TABLE reminders (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    lookup_key TEXT REFERENCES people(lookup_key) ON DELETE SET NULL,
    title TEXT NOT NULL,
    due_at TEXT NOT NULL DEFAULT '',
    completed INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
);

CREATE INDEX idx_reminders_open ON reminders(completed, id DESC);
