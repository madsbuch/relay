CREATE TABLE cadence_presets (
    days INTEGER PRIMARY KEY NOT NULL CHECK (days > 0)
);

INSERT INTO cadence_presets (days) VALUES (7), (14), (30), (90);
