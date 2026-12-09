//! Migration 25 (CHANNEL_PLAN slice S2b): interaction ids as text, an explicit `cleared` mark, the `slack` source, `channel_seen`.

/// The outbox goes to a holding table first: dropping `interactions` then cannot null `interaction_id`.
/// Every table is copied with explicit columns and ids kept. Sequences are carried so no top id is reused.
/// An old message id below 1 becomes its positive text with `cleared = 1`. An old 0 chat or thread becomes ''.
pub(super) const SQL: &str = "CREATE TABLE seq25_hold AS SELECT name, seq FROM sqlite_sequence
        WHERE name IN ('interactions', 'channel_outbox', 'queued_inputs', 'injection_markers');
    CREATE TABLE channel_outbox_hold AS SELECT id, task_id, channel, area_ref, thread_ref, step, group_id, kind, text,
        event_key, alert, state, attempts, next_try_at, created_at, keyboard, card_id, interaction_id FROM channel_outbox;
    DROP TABLE channel_outbox;
    CREATE TABLE interactions_n (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        session_id TEXT NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('permission', 'question', 'plan')),
        summary TEXT NOT NULL,
        state TEXT NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'resolved', 'cancelled', 'expired')),
        answer TEXT CHECK (answer IN ('allow', 'deny')),
        resolved_by TEXT,
        area_ref TEXT NOT NULL DEFAULT '',
        thread_ref TEXT NOT NULL DEFAULT '',
        message_ref TEXT,
        cleared INTEGER NOT NULL DEFAULT 0 CHECK (cleared IN (0, 1)),
        created_at INTEGER NOT NULL,
        expires_at INTEGER NOT NULL,
        resolved_at INTEGER,
        choice INTEGER,
        payload TEXT,
        channel TEXT NOT NULL DEFAULT 'telegram',
        CHECK (resolved_by IS NULL OR resolved_by = 'desktop' OR resolved_by = channel)
    ) STRICT;
    INSERT INTO interactions_n (id, task_id, session_id, kind, summary, state, answer, resolved_by, area_ref, thread_ref,
        message_ref, cleared, created_at, expires_at, resolved_at, choice, payload)
        SELECT id, task_id, session_id, kind, summary, state, answer, resolved_by,
        CASE WHEN chat_id = 0 THEN '' ELSE CAST(chat_id AS TEXT) END,
        CASE WHEN thread_id = 0 THEN '' ELSE CAST(thread_id AS TEXT) END,
        CASE WHEN message_id IS NULL THEN NULL ELSE CAST(abs(message_id) AS TEXT) END,
        CASE WHEN message_id <= 0 THEN 1 ELSE 0 END,
        created_at, expires_at, resolved_at, choice, payload FROM interactions;
    DROP TABLE interactions;
    ALTER TABLE interactions_n RENAME TO interactions;
    CREATE INDEX interactions_task ON interactions (task_id, state);
    CREATE TABLE channel_outbox (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        task_id TEXT REFERENCES tasks(id) ON DELETE CASCADE,
        area_ref TEXT NOT NULL DEFAULT '',
        thread_ref TEXT NOT NULL DEFAULT '',
        step INTEGER NOT NULL DEFAULT 0 CHECK (step BETWEEN 0 AND 2),
        group_id INTEGER NOT NULL DEFAULT 0,
        kind TEXT NOT NULL CHECK (kind IN ('message', 'topic_active', 'topic_done', 'topic_archived', 'farewell')),
        text TEXT NOT NULL,
        event_key TEXT,
        alert INTEGER NOT NULL DEFAULT 0 CHECK (alert IN (0, 1)),
        state TEXT NOT NULL DEFAULT 'queued' CHECK (state IN ('queued', 'sent')),
        attempts INTEGER NOT NULL DEFAULT 0,
        next_try_at INTEGER NOT NULL DEFAULT 0,
        created_at INTEGER NOT NULL,
        keyboard TEXT,
        card_id INTEGER REFERENCES channel_cards(id) ON DELETE SET NULL,
        interaction_id INTEGER REFERENCES interactions(id) ON DELETE SET NULL,
        channel TEXT NOT NULL DEFAULT 'telegram',
        UNIQUE (channel, event_key)
    ) STRICT;
    INSERT INTO channel_outbox (id, task_id, area_ref, thread_ref, step, group_id, kind, text, event_key, alert, state,
        attempts, next_try_at, created_at, keyboard, card_id, interaction_id, channel)
        SELECT id, task_id, area_ref, thread_ref, step, group_id, kind, text, event_key, alert, state, attempts,
        next_try_at, created_at, keyboard, card_id, interaction_id, channel FROM channel_outbox_hold;
    CREATE INDEX channel_outbox_task ON channel_outbox (task_id, state, id);
    DROP TABLE channel_outbox_hold;
    CREATE TABLE queued_inputs_n (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        text TEXT NOT NULL CHECK (text <> '' AND length(CAST(text AS BLOB)) <= 65536),
        source TEXT NOT NULL CHECK (source IN ('desktop', 'telegram', 'slack', 'reminder', 'recovery')),
        state TEXT NOT NULL DEFAULT 'QUEUED' CHECK (state IN ('QUEUED', 'DELIVERED')),
        created_at TEXT NOT NULL,
        delivered_at TEXT NOT NULL DEFAULT '',
        CHECK ((state = 'DELIVERED') = (delivered_at <> ''))
    ) STRICT;
    INSERT INTO queued_inputs_n (id, task_id, text, source, state, created_at, delivered_at)
        SELECT id, task_id, text, source, state, created_at, delivered_at FROM queued_inputs;
    DROP TABLE queued_inputs;
    ALTER TABLE queued_inputs_n RENAME TO queued_inputs;
    CREATE INDEX queued_inputs_task ON queued_inputs (task_id, state, id);
    CREATE TABLE injection_markers_n (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        prompt_text TEXT NOT NULL CHECK (prompt_text <> ''),
        source TEXT NOT NULL CHECK (source IN ('desktop', 'telegram', 'slack', 'reminder', 'recovery')),
        created_at TEXT NOT NULL
    ) STRICT;
    INSERT INTO injection_markers_n (id, task_id, prompt_text, source, created_at)
        SELECT id, task_id, prompt_text, source, created_at FROM injection_markers;
    DROP TABLE injection_markers;
    ALTER TABLE injection_markers_n RENAME TO injection_markers;
    CREATE INDEX injection_markers_task ON injection_markers (task_id, id);
    DELETE FROM sqlite_sequence
        WHERE name IN ('interactions', 'channel_outbox', 'queued_inputs', 'injection_markers');
    INSERT INTO sqlite_sequence (name, seq) SELECT name, seq FROM (
        SELECT 'interactions' AS name, max(coalesce((SELECT seq FROM seq25_hold WHERE name = 'interactions'), 0),
            coalesce((SELECT max(id) FROM interactions), 0)) AS seq
        UNION ALL SELECT 'channel_outbox', max(coalesce((SELECT seq FROM seq25_hold WHERE name = 'channel_outbox'), 0),
            coalesce((SELECT max(id) FROM channel_outbox), 0))
        UNION ALL SELECT 'queued_inputs', max(coalesce((SELECT seq FROM seq25_hold WHERE name = 'queued_inputs'), 0),
            coalesce((SELECT max(id) FROM queued_inputs), 0))
        UNION ALL SELECT 'injection_markers',
            max(coalesce((SELECT seq FROM seq25_hold WHERE name = 'injection_markers'), 0),
            coalesce((SELECT max(id) FROM injection_markers), 0))
    ) WHERE seq > 0;
    DROP TABLE seq25_hold;
    CREATE TABLE channel_seen (
        channel TEXT NOT NULL,
        key TEXT NOT NULL,
        seen_at INTEGER NOT NULL,
        PRIMARY KEY (channel, key)
    ) STRICT;";
