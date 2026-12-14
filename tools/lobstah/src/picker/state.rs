//! The picker state: the tasks, the filter, the scope and the cursor. Pure, no terminal.
//! Every change returns a new value. A change of query or scope puts the cursor on row 0 and the
//! focus on the input, as Go does (taskpicker.go:359-381).

use super::filter::{Fields, Scope, filter_tasks};

/// One task row, in the shape the picker reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub short_id: String,
    pub title: String,
    pub slug: String,
    pub lifecycle: String,
    pub turn: String,
    pub runtime: String,
    pub tmux_alive: bool,
    pub attached: usize,
    /// RFC 3339 UTC text, used to sort by activity.
    pub updated_at: String,
    /// The same time in epoch seconds, used for the age column.
    pub activity: i64,
}

/// Deep search rows: the task indexes in hit order and one snippet per row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeepRows {
    pub visible: Vec<usize>,
    pub snippets: Vec<String>,
}

/// The deep search view. `rows` is `None` until an answer arrives, or when the index is unavailable.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Deep {
    pub on: bool,
    pub searching: bool,
    pub status: String,
    pub rows: Option<DeepRows>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    pub prompt: String,
    pub tasks: Vec<Item>,
    pub include_done: bool,
    pub query: String,
    pub scope: Scope,
    pub cursor: usize,
    pub list_focused: bool,
    /// Indexes into `tasks`, in display order.
    pub visible: Vec<usize>,
    pub deep: Deep,
}

fn fields(t: &Item) -> Fields<'_> {
    Fields { title: &t.title, slug: &t.slug, short_id: &t.short_id, lifecycle: &t.lifecycle, updated_at: &t.updated_at }
}

fn drop_row(d: &DeepRows, row: usize) -> DeepRows {
    let kept: Vec<(usize, String)> = (d.visible.iter().copied().zip(d.snippets.iter().cloned()))
        .filter(|(v, _)| *v != row)
        .map(|(v, s)| (if v > row { v.saturating_sub(1) } else { v }, s))
        .collect();
    DeepRows { visible: kept.iter().map(|k| k.0).collect(), snippets: kept.into_iter().map(|k| k.1).collect() }
}

impl State {
    /// Scope open, empty query, cursor 0. The list has focus when it has rows (taskpicker.go:176).
    #[must_use]
    pub fn new(prompt: &str, tasks: Vec<Item>, include_done: bool) -> Self {
        let blank = Self {
            prompt: prompt.to_owned(),
            tasks,
            include_done,
            query: String::new(),
            scope: Scope::Open,
            cursor: 0,
            list_focused: false,
            visible: Vec::new(),
            deep: Deep::default(),
        };
        let visible = blank.rows();
        let list_focused = !visible.is_empty();
        Self { visible, list_focused, ..blank }
    }

    /// The rows the query and scope give: deep rows when deep search has an answer, else the title filter.
    fn rows(&self) -> Vec<usize> {
        if let (true, false, Some(deep)) = (self.deep.on, self.query.trim().is_empty(), &self.deep.rows) {
            return deep.visible.clone();
        }
        let indexed: Vec<(usize, &Item)> = self.tasks.iter().enumerate().collect();
        filter_tasks(&indexed, |p| fields(p.1), &self.query, self.scope).into_iter().map(|p| p.0).collect()
    }

    /// The deep snippets that line up with `visible`, or none.
    #[must_use]
    pub fn snippets(&self) -> &[String] {
        match (&self.deep.rows, self.deep.on, self.query.trim().is_empty()) {
            (Some(d), true, false) => &d.snippets,
            _ => &[],
        }
    }

    /// Refilters and puts the cursor on row 0 with the focus on the input.
    fn reset(self) -> Self {
        let visible = self.rows();
        Self { visible, cursor: 0, list_focused: false, ..self }
    }

    #[must_use]
    pub fn with_query(self, query: String) -> Self {
        Self { query, ..self }.reset()
    }

    /// Toggles between open tasks and the wide scope. `include_done` limits the wide scope (B4 rule 3).
    #[must_use]
    pub fn with_scope_toggled(self) -> Self {
        let wide = if self.include_done { Scope::ByActivityWithDone } else { Scope::ByActivity };
        let scope = if self.scope == Scope::Open { wide } else { Scope::Open };
        Self { scope, ..self }.reset()
    }

    /// Replaces the deep state and refilters. The cursor stays inside the new rows, the focus is kept.
    #[must_use]
    pub fn with_deep(self, deep: Deep) -> Self {
        let next = Self { deep, ..self };
        let visible = next.rows();
        let cursor = next.cursor.min(visible.len().saturating_sub(1));
        Self { visible, cursor, ..next }
    }

    /// Replaces the title of `tasks[row]` and refilters. The cursor stays inside the rows.
    #[must_use]
    pub fn with_title(self, row: usize, title: &str) -> Self {
        let tasks = self
            .tasks
            .iter()
            .enumerate()
            .map(|(i, t)| if i == row { Item { title: title.to_owned(), ..t.clone() } } else { t.clone() })
            .collect();
        let deep = self.deep.clone();
        Self { tasks, ..self }.with_deep(deep)
    }

    /// Removes `tasks[row]`, shifts the deep rows and keeps the cursor in range. No rows left: focus on the input.
    #[must_use]
    pub fn without_task(self, row: usize) -> Self {
        let tasks = self.tasks.iter().enumerate().filter(|(i, _)| *i != row).map(|(_, t)| t.clone()).collect();
        let deep = Deep { rows: self.deep.rows.as_ref().map(|d| drop_row(d, row)), ..self.deep.clone() };
        let next = Self { tasks, ..self }.with_deep(deep);
        let list_focused = next.list_focused && !next.visible.is_empty();
        Self { list_focused, ..next }
    }

    #[must_use]
    pub fn with_cursor(self, cursor: usize, list_focused: bool) -> Self {
        Self { cursor, list_focused, ..self }
    }

    /// The index in `tasks` of the row under the cursor.
    #[must_use]
    pub fn current(&self) -> Option<usize> {
        self.visible.get(self.cursor).copied()
    }

    /// True when the scope is wider than open (the header says `all`).
    #[must_use]
    pub fn scope_all(&self) -> bool {
        self.scope != Scope::Open
    }
}
