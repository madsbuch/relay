-- What each request to the operator's model cost, as OpenRouter reported it (US dollars),
-- so Settings can show what the operator has cost in all.
CREATE TABLE operator_usage (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    at INTEGER NOT NULL,
    model TEXT NOT NULL,
    prompt_tokens INTEGER NOT NULL,
    completion_tokens INTEGER NOT NULL,
    cost REAL NOT NULL
);
