CREATE TABLE host_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    settings TEXT NOT NULL
);
INSERT INTO host_settings (id, settings) VALUES (1, '{}');

CREATE TABLE projects (
    position INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    name TEXT
);

CREATE TABLE worktrees (
    position INTEGER PRIMARY KEY,
    id TEXT NOT NULL,
    path TEXT NOT NULL,
    main TEXT NOT NULL,
    sub TEXT NOT NULL,
    branch TEXT NOT NULL,
    created_ms TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('creating', 'ready', 'removed')),
    owner_provider TEXT,
    owner_session_id TEXT,
    CHECK ((owner_provider IS NULL) = (owner_session_id IS NULL))
);

CREATE TABLE session_marks (
    provider TEXT NOT NULL,
    session_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('unread', 'archived', 'managed')),
    PRIMARY KEY (provider, session_id, kind)
) WITHOUT ROWID;

PRAGMA user_version = 1;
