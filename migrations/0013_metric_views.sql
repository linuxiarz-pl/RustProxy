CREATE TABLE IF NOT EXISTS metric_views (
    administrator_id INTEGER NOT NULL CHECK (administrator_id = 1),
    id TEXT NOT NULL CHECK (length(id) = 8),
    name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 64),
    document TEXT NOT NULL CHECK (length(document) BETWEEN 2 AND 16384),
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (administrator_id, id),
    UNIQUE (administrator_id, name),
    FOREIGN KEY (administrator_id) REFERENCES administrator(id) ON DELETE CASCADE
);
