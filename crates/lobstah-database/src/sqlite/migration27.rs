//! Migration 27 (PARITY package 6): the prediction tables of the Go original, in their final shape.

/// `bets` holds the claim and the standing confidence. `bet_forecasts` holds every stated confidence.
/// A withdrawn bet leaves `resolved_at` and `outcome` NULL. Times are RFC 3339 text.
pub(super) const SQL: &str = "CREATE TABLE IF NOT EXISTS bets (
        id TEXT PRIMARY KEY,
        claim TEXT NOT NULL,
        domain TEXT NOT NULL CHECK (domain IN ('architecture', 'effort', 'risk')),
        confidence REAL NOT NULL CHECK (confidence > 0 AND confidence < 1),
        task_id TEXT REFERENCES tasks(id),
        opened_at TEXT NOT NULL,
        due_at TEXT,
        resolved_at TEXT,
        outcome INTEGER CHECK (outcome IN (0, 1)),
        note TEXT,
        withdrawn_at TEXT,
        resolves TEXT NOT NULL DEFAULT '',
        CHECK ((resolved_at IS NULL) = (outcome IS NULL))
    );
    CREATE INDEX IF NOT EXISTS idx_bets_open ON bets(domain) WHERE resolved_at IS NULL;
    CREATE INDEX IF NOT EXISTS idx_bets_resolved ON bets(domain, resolved_at) WHERE resolved_at IS NOT NULL;
    CREATE TABLE IF NOT EXISTS bet_forecasts (
        id INTEGER PRIMARY KEY,
        bet_id TEXT NOT NULL REFERENCES bets(id) ON DELETE CASCADE,
        confidence REAL NOT NULL CHECK (confidence > 0 AND confidence < 1),
        stated_at TEXT NOT NULL,
        reason TEXT NOT NULL DEFAULT ''
    );
    CREATE INDEX IF NOT EXISTS idx_bet_forecasts_bet ON bet_forecasts(bet_id, stated_at);";
