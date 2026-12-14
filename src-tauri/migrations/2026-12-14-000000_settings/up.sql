-- Small app settings kept in Relay's own database (the operator's API key and model).
CREATE TABLE settings (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);
