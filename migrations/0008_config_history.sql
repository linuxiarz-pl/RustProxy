CREATE TABLE IF NOT EXISTS configuration_history (
    revision INTEGER PRIMARY KEY CHECK (revision >= 0),
    time INTEGER NOT NULL,
    actor TEXT NOT NULL,
    document TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS configuration_history_time
    ON configuration_history(time DESC, revision DESC);
