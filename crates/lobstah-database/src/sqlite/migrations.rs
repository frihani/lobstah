//! The forward-only schema steps of the SQLite store.

/// Forward-only migrations. Entry `n` takes the schema from version `n` to `n + 1`.
pub(super) const MIGRATIONS: &[&str] = &[
    "CREATE TABLE tasks (
        id TEXT PRIMARY KEY,
        short_id TEXT NOT NULL,
        title TEXT NOT NULL,
        slug TEXT NOT NULL,
        origin TEXT NOT NULL,
        cwd TEXT NOT NULL,
        lifecycle TEXT NOT NULL,
        runtime TEXT NOT NULL,
        turn TEXT NOT NULL,
        claude_session_id TEXT NOT NULL,
        tmux_session TEXT NOT NULL UNIQUE,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    ) STRICT;
    CREATE INDEX tasks_short_id ON tasks (short_id);",
    // The turn starts as NEW, as the spec names it. Rows written before this slice hold NONE.
    "ALTER TABLE tasks ADD COLUMN runtime_id TEXT NOT NULL DEFAULT '';
    UPDATE tasks SET turn = 'NEW' WHERE turn = 'NONE';",
    // Empty text means not done. Rows already done get their last update time.
    "ALTER TABLE tasks ADD COLUMN completed_at TEXT NOT NULL DEFAULT '';
    UPDATE tasks SET completed_at = updated_at WHERE lifecycle = 'DONE';",
    // Recovery state after a restart, and whether Claude ever started under the task's session id.
    // A LIVE runtime or a turn past NEW proves Claude started.
    "ALTER TABLE tasks ADD COLUMN recovery TEXT NOT NULL DEFAULT 'NONE';
    ALTER TABLE tasks ADD COLUMN claude_started INTEGER NOT NULL DEFAULT 0;
    UPDATE tasks SET claude_started = 1 WHERE runtime = 'LIVE' OR turn <> 'NEW';",
    // The extra Claude arguments from create. Each is stored after a unit separator. Empty text is no arguments.
    "ALTER TABLE tasks ADD COLUMN launch_args TEXT NOT NULL DEFAULT '';",
    // 1 while the title and slug still come from the directory. Every row that exists now counts as promoted.
    "ALTER TABLE tasks ADD COLUMN provisional INTEGER NOT NULL DEFAULT 0;",
    // The planned folder path. Empty text means none. The daemon creates nothing there.
    "ALTER TABLE tasks ADD COLUMN task_path TEXT NOT NULL DEFAULT '';",
    // The newest replies of each task, for the run offer. The daemon keeps 10 per task. A deleted task takes them along.
    "CREATE TABLE task_replies (
        seq INTEGER PRIMARY KEY AUTOINCREMENT,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        created_at TEXT NOT NULL,
        body TEXT NOT NULL
    ) STRICT;
    CREATE INDEX task_replies_task ON task_replies (task_id, seq);",
    // The first prompt of a task, at most 4096 bytes, for `task.md`. It is read only by `keep`. Empty text means none.
    "ALTER TABLE tasks ADD COLUMN first_prompt TEXT NOT NULL DEFAULT '';",
    // 1 when the folder was adopted from the Go original at import. `keep` then never writes its `task.md`.
    "ALTER TABLE tasks ADD COLUMN adopted INTEGER NOT NULL DEFAULT 0;",
    // One row per turn: the prompt and the reply, for later search. A deleted task takes its turns along.
    "CREATE TABLE turns (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        state TEXT NOT NULL CHECK (state IN ('IN_PROGRESS', 'COMPLETED', 'INTERRUPTED')),
        prompt TEXT NOT NULL,
        reply TEXT NOT NULL DEFAULT '',
        started_at TEXT NOT NULL,
        ended_at TEXT NOT NULL DEFAULT ''
    ) STRICT;
    CREATE INDEX turns_task ON turns (task_id, id);",
    // One row per reminder (SPEC 68.2). Empty text means unset. A deleted task takes its reminders along.
    // Part 1 stores the rows only. Nothing fires them. `stop_when_idle` on the task is not stored yet.
    "CREATE TABLE reminders (
        id TEXT PRIMARY KEY,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        prompt TEXT NOT NULL CHECK (prompt <> ''),
        created_at TEXT NOT NULL,
        due_at TEXT NOT NULL CHECK (due_at <> ''),
        fired_at TEXT NOT NULL DEFAULT '',
        fired_via TEXT NOT NULL DEFAULT '' CHECK (fired_via IN ('', 'inject', 'queue', 'resume_then_inject')),
        cancelled_at TEXT NOT NULL DEFAULT '',
        recur TEXT NOT NULL DEFAULT '',
        keep_open INTEGER NOT NULL DEFAULT 0 CHECK (keep_open IN (0, 1)),
        stuck_notified_at TEXT NOT NULL DEFAULT '',
        CHECK ((fired_at = '') = (fired_via = '')),
        CHECK (fired_at = '' OR cancelled_at = '')
    ) STRICT;
    CREATE INDEX reminders_task ON reminders (task_id);
    CREATE INDEX reminders_due ON reminders (due_at);",
    // The input queue and the injection markers (SPEC 22, 23, 39). A deleted task takes both along.
    // The marker holds the normalized text, not a hash: the workspace has no SHA-256 crate.
    "CREATE TABLE queued_inputs (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        text TEXT NOT NULL CHECK (text <> '' AND length(CAST(text AS BLOB)) <= 65536),
        source TEXT NOT NULL CHECK (source IN ('desktop', 'telegram', 'reminder', 'recovery')),
        state TEXT NOT NULL DEFAULT 'QUEUED' CHECK (state IN ('QUEUED', 'DELIVERED')),
        created_at TEXT NOT NULL,
        delivered_at TEXT NOT NULL DEFAULT '',
        CHECK ((state = 'DELIVERED') = (delivered_at <> ''))
    ) STRICT;
    CREATE INDEX queued_inputs_task ON queued_inputs (task_id, state, id);
    CREATE TABLE injection_markers (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        prompt_text TEXT NOT NULL CHECK (prompt_text <> ''),
        source TEXT NOT NULL CHECK (source IN ('desktop', 'telegram', 'reminder', 'recovery')),
        created_at TEXT NOT NULL
    ) STRICT;
    CREATE INDEX injection_markers_task ON injection_markers (task_id, id);",
    // 1 when the session should stop once it is idle after a reminder (SPEC 68.9). Firing sets it. A typed prompt clears it.
    "ALTER TABLE tasks ADD COLUMN stop_when_idle INTEGER NOT NULL DEFAULT 0 CHECK (stop_when_idle IN (0, 1));",
    // The last own-session hook event or injection of a task (SPEC 39), for the idle stop. Empty means none: no old task is idle.
    "ALTER TABLE tasks ADD COLUMN last_activity_at TEXT NOT NULL DEFAULT '';",
    // The next Telegram update offset: one row, written before an update is handled (TELEGRAM_PLAN section 2).
    "CREATE TABLE telegram_state (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        next_offset INTEGER NOT NULL
    ) STRICT;",
    // One forum topic per task (TELEGRAM_PLAN slice T3). `closed` is written only after Telegram confirms.
    // `recreate_ok_at` is the earliest time (Unix ms) a gone topic may be replaced: 0 for a first topic,
    // -1 for a replacement until a send, an edit, a close or a reopen of it is confirmed.
    "CREATE TABLE telegram_topics (
        task_id TEXT PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
        chat_id INTEGER NOT NULL,
        thread_id INTEGER NOT NULL,
        current_title TEXT NOT NULL,
        closed INTEGER NOT NULL DEFAULT 0 CHECK (closed IN (0, 1)),
        recreate_ok_at INTEGER NOT NULL DEFAULT 0,
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL
    ) STRICT;",
    // The Telegram outbox: redacted text only. Times are Unix milliseconds. `group_id` ties the chunks of one message.
    // A `farewell` row outlives its task: `task_id` is NULL, it holds the chat and thread itself (`text` is the title)
    // and `step` counts the calls done: 0 message, 1 relabel, 2 close (SPEC 31.1).
    "CREATE TABLE telegram_outbox (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        task_id TEXT REFERENCES tasks(id) ON DELETE CASCADE,
        chat_id INTEGER NOT NULL DEFAULT 0,
        thread_id INTEGER NOT NULL DEFAULT 0,
        step INTEGER NOT NULL DEFAULT 0 CHECK (step BETWEEN 0 AND 2),
        group_id INTEGER NOT NULL DEFAULT 0,
        kind TEXT NOT NULL CHECK (kind IN ('message', 'topic_active', 'topic_done', 'topic_archived', 'farewell')),
        text TEXT NOT NULL,
        event_key TEXT UNIQUE,
        alert INTEGER NOT NULL DEFAULT 0 CHECK (alert IN (0, 1)),
        state TEXT NOT NULL DEFAULT 'queued' CHECK (state IN ('queued', 'sent')),
        attempts INTEGER NOT NULL DEFAULT 0,
        next_try_at INTEGER NOT NULL DEFAULT 0,
        created_at INTEGER NOT NULL
    ) STRICT;
    CREATE INDEX telegram_outbox_task ON telegram_outbox (task_id, state, id);",
    // Telegram inline-button cards (TELEGRAM_PLAN slice T6). `payload` stays local: for `run` it lists the offered command
    // lines as stored. An outbox row may carry a keyboard (redacted labels and callback data) and the card it belongs to.
    "CREATE TABLE telegram_cards (
        id INTEGER PRIMARY KEY,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        kind TEXT NOT NULL CHECK (kind IN ('run', 'reopen')),
        chat_id INTEGER NOT NULL,
        thread_id INTEGER NOT NULL,
        message_id INTEGER,
        payload TEXT NOT NULL,
        state TEXT NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'used', 'cancelled')),
        created_at INTEGER NOT NULL
    ) STRICT;
    CREATE INDEX telegram_cards_task ON telegram_cards (task_id, kind, state);
    ALTER TABLE telegram_outbox ADD COLUMN keyboard TEXT;
    ALTER TABLE telegram_outbox ADD COLUMN card_id INTEGER REFERENCES telegram_cards(id) ON DELETE SET NULL;",
    // Interactions (TELEGRAM_PLAN slice T7a): one row per permission request of Claude. `summary` is local only.
    // `answer` is set by the one conditional update that moves `state` from `pending`. The Telegram card message is
    // stored on the row, so the committed CHECK of `telegram_cards` stays as it is. An outbox row may carry the id.
    "CREATE TABLE interactions (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        session_id TEXT NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('permission', 'question', 'plan')),
        summary TEXT NOT NULL,
        state TEXT NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'resolved', 'cancelled', 'expired')),
        answer TEXT CHECK (answer IN ('allow', 'deny')),
        resolved_by TEXT CHECK (resolved_by IN ('telegram', 'desktop')),
        chat_id INTEGER NOT NULL DEFAULT 0,
        thread_id INTEGER NOT NULL DEFAULT 0,
        message_id INTEGER,
        created_at INTEGER NOT NULL,
        expires_at INTEGER NOT NULL,
        resolved_at INTEGER
    ) STRICT;
    CREATE INDEX interactions_task ON interactions (task_id, state);
    ALTER TABLE telegram_outbox ADD COLUMN interaction_id INTEGER REFERENCES interactions(id) ON DELETE SET NULL;",
    // Question cards: the chosen option index and the options as received (local only). `answer` stays NULL.
    "ALTER TABLE interactions ADD COLUMN choice INTEGER;
    ALTER TABLE interactions ADD COLUMN payload TEXT;",
    // The topic icon last set, as `Icon::code`. 0 means not known: the icon pass sets it at its next run.
    "ALTER TABLE telegram_topics ADD COLUMN icon INTEGER NOT NULL DEFAULT 0;",
    // Channel tables (CHANNEL_PLAN slice S1): the four `telegram_*` tables get `channel_*` names and a `channel` column.
    // Existing rows are Telegram rows. Renames rewrite the foreign keys that point at the tables. Indexes are
    // recreated under new names. `channel_state` holds one cursor row per channel: it is rebuilt, rows copied first.
    "ALTER TABLE telegram_cards RENAME TO channel_cards;
    ALTER TABLE telegram_outbox RENAME TO channel_outbox;
    ALTER TABLE telegram_topics RENAME TO channel_surfaces;
    ALTER TABLE channel_cards ADD COLUMN channel TEXT NOT NULL DEFAULT 'telegram';
    ALTER TABLE channel_outbox ADD COLUMN channel TEXT NOT NULL DEFAULT 'telegram';
    ALTER TABLE channel_surfaces ADD COLUMN channel TEXT NOT NULL DEFAULT 'telegram';
    DROP INDEX telegram_outbox_task;
    CREATE INDEX channel_outbox_task ON channel_outbox (task_id, state, id);
    DROP INDEX telegram_cards_task;
    CREATE INDEX channel_cards_task ON channel_cards (task_id, kind, state);
    CREATE TABLE channel_state (
        channel TEXT NOT NULL PRIMARY KEY,
        next_offset INTEGER NOT NULL
    ) STRICT;
    INSERT INTO channel_state (channel, next_offset) SELECT 'telegram', next_offset FROM telegram_state;
    DROP TABLE telegram_state;",
    // Channel ids as text (CHANNEL_PLAN slice S2a). `chat_id`, `thread_id`, `message_id` become `area_ref`, `thread_ref`,
    // `message_ref` TEXT, `next_offset` becomes the text `cursor`. An outbox 0 (none) becomes ''. Each table is
    // copied, dropped and renamed. The outbox goes first to a holding table without foreign keys: dropping `channel_cards`
    // then cannot null `card_id`. The outbox sequence is carried so a deleted top id is never reused.
    "CREATE TABLE channel_surfaces_n (
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        channel TEXT NOT NULL DEFAULT 'telegram',
        area_ref TEXT NOT NULL,
        thread_ref TEXT NOT NULL,
        header_ref TEXT NOT NULL DEFAULT '',
        current_title TEXT NOT NULL,
        closed INTEGER NOT NULL DEFAULT 0 CHECK (closed IN (0, 1)),
        recreate_ok_at INTEGER NOT NULL DEFAULT 0,
        icon INTEGER NOT NULL DEFAULT 0,
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL,
        PRIMARY KEY (task_id, channel)
    ) STRICT;
    INSERT INTO channel_surfaces_n (task_id, channel, area_ref, thread_ref, current_title, closed, recreate_ok_at, icon,
        created_at, updated_at)
        SELECT task_id, channel, CAST(chat_id AS TEXT), CAST(thread_id AS TEXT), current_title, closed, recreate_ok_at,
        icon, created_at, updated_at FROM channel_surfaces;
    DROP TABLE channel_surfaces;
    ALTER TABLE channel_surfaces_n RENAME TO channel_surfaces;
    CREATE TABLE channel_outbox_hold AS SELECT id, task_id, channel, chat_id, thread_id, step, group_id, kind, text,
        event_key, alert, state, attempts, next_try_at, created_at, keyboard, card_id, interaction_id FROM channel_outbox;
    CREATE TABLE channel_outbox_seq_hold AS
        SELECT coalesce((SELECT seq FROM sqlite_sequence WHERE name = 'channel_outbox'), 0) AS seq;
    DROP TABLE channel_outbox;
    CREATE TABLE channel_cards_n (
        id INTEGER PRIMARY KEY,
        task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        kind TEXT NOT NULL CHECK (kind IN ('run', 'reopen')),
        area_ref TEXT NOT NULL,
        thread_ref TEXT NOT NULL,
        message_ref TEXT,
        payload TEXT NOT NULL,
        state TEXT NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'used', 'cancelled')),
        created_at INTEGER NOT NULL,
        channel TEXT NOT NULL DEFAULT 'telegram'
    ) STRICT;
    INSERT INTO channel_cards_n (id, task_id, kind, area_ref, thread_ref, message_ref, payload, state, created_at, channel)
        SELECT id, task_id, kind, CAST(chat_id AS TEXT), CAST(thread_id AS TEXT), CAST(message_id AS TEXT), payload,
        state, created_at, channel FROM channel_cards;
    DROP TABLE channel_cards;
    ALTER TABLE channel_cards_n RENAME TO channel_cards;
    CREATE INDEX channel_cards_task ON channel_cards (task_id, kind, state);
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
        SELECT id, task_id, CASE WHEN chat_id = 0 THEN '' ELSE CAST(chat_id AS TEXT) END,
        CASE WHEN thread_id = 0 THEN '' ELSE CAST(thread_id AS TEXT) END, step, group_id, kind, text, event_key, alert,
        state, attempts, next_try_at, created_at, keyboard, card_id, interaction_id, channel FROM channel_outbox_hold;
    CREATE INDEX channel_outbox_task ON channel_outbox (task_id, state, id);
    DELETE FROM sqlite_sequence WHERE name = 'channel_outbox';
    INSERT INTO sqlite_sequence (name, seq)
        SELECT 'channel_outbox', max(seq, coalesce((SELECT max(id) FROM channel_outbox), 0)) FROM channel_outbox_seq_hold
        WHERE max(seq, coalesce((SELECT max(id) FROM channel_outbox), 0)) > 0;
    DROP TABLE channel_outbox_hold;
    DROP TABLE channel_outbox_seq_hold;
    CREATE TABLE channel_state_n (
        channel TEXT NOT NULL PRIMARY KEY,
        cursor TEXT NOT NULL
    ) STRICT;
    INSERT INTO channel_state_n (channel, cursor) SELECT channel, CAST(next_offset AS TEXT) FROM channel_state;
    DROP TABLE channel_state;
    ALTER TABLE channel_state_n RENAME TO channel_state;",
    // Interaction ids as text, the `cleared` column, the `slack` source, `channel_seen` (CHANNEL_PLAN slice S2b).
    super::migration25::SQL,
    // The session title Claude reported, kept until the task is done or archived. NULL means none.
    "ALTER TABLE tasks ADD COLUMN pending_title TEXT;",
    // The predictions: `bets` and `bet_forecasts`, as the Go original ends with them.
    super::migration27::SQL,
    // The star a person pinned on a task. RFC 3339 text. NULL means not starred.
    "ALTER TABLE tasks ADD COLUMN starred_at TEXT;",
];
