-- Account-scoped administration UI preferences. These are control-plane view state,
-- separate from the revisioned proxy configuration document.
CREATE TABLE IF NOT EXISTS admin_preferences (
    administrator_id INTEGER PRIMARY KEY CHECK (administrator_id = 1),
    document TEXT NOT NULL CHECK (length(document) BETWEEN 2 AND 4096),
    FOREIGN KEY (administrator_id) REFERENCES administrator(id) ON DELETE CASCADE
);
