//! Application state and the rules that drive it.
//!
//! Nothing here touches the terminal, the process table, or signals: the event
//! loop feeds it key events and snapshots, drains the requests it produces, and
//! renders it. That keeps the interesting behaviour — selection, freezing,
//! confirmation, refusals — testable without a real process.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::time::{Duration, Instant};

use nucleo::pattern::{CaseMatching, Normalization};
use nucleo::{Config, Nucleo, Utf32String};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use sysinfo::Pid;

use crate::cli::Args;
use crate::kill::{
    Dispatch, KillScope, KillTarget, PendingKill, Sig, own_group, own_pid, process_group,
};
use crate::proc::ProcRow;

/// The matcher searches one column: name and command line concatenated.
const HAYSTACK_COLUMNS: u32 = 1;

/// How long `tick` waits for the matcher each frame.
const TICK_TIMEOUT_MS: u64 = 10;

/// Rows moved by pageup/pagedown before the first draw has measured the table.
const DEFAULT_PAGE: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Error,
}

/// The editable filter line.
///
/// The cursor is a *char* index rather than a byte offset, so a multi-byte
/// process name cannot be split mid-codepoint.
#[derive(Debug, Default)]
pub struct FilterField {
    text: String,
    cursor: usize,
}

impl FilterField {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    fn char_count(&self) -> usize {
        self.text.chars().count()
    }

    /// Byte offset of char index `i`, saturating to the end of the string.
    fn byte_at(&self, index: usize) -> usize {
        self.text
            .char_indices()
            .nth(index)
            .map_or(self.text.len(), |(byte, _)| byte)
    }

    pub fn insert(&mut self, c: char) {
        let at = self.byte_at(self.cursor);
        self.text.insert(at, c);
        self.cursor += 1;
    }

    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let (start, end) = (self.byte_at(self.cursor - 1), self.byte_at(self.cursor));
        self.text.replace_range(start..end, "");
        self.cursor -= 1;
    }

    pub fn delete(&mut self) {
        if self.cursor >= self.char_count() {
            return;
        }
        let (start, end) = (self.byte_at(self.cursor), self.byte_at(self.cursor + 1));
        self.text.replace_range(start..end, "");
    }

    pub fn move_left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn move_right(&mut self) {
        self.cursor = (self.cursor + 1).min(self.char_count());
    }

    pub fn move_home(&mut self) {
        self.cursor = 0;
    }

    pub fn move_end(&mut self) {
        self.cursor = self.char_count();
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }

    /// Split at the cursor for rendering: text before it, the character under
    /// it (if any), and the text after it.
    pub fn parts(&self) -> (String, Option<char>, String) {
        let before: String = self.text.chars().take(self.cursor).collect();
        let mut rest = self.text.chars().skip(self.cursor);
        let at = rest.next();
        (before, at, rest.collect())
    }
}

/// Which column the list is ordered by. One variant per table column, so a
/// header click maps onto the sort one-to-one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortColumn {
    Pid,
    Name,
    User,
    Cpu,
    Mem,
    Cmd,
}

impl SortColumn {
    /// The direction a column starts with when first clicked: numbers lead
    /// with the busiest end, text with the alphabet.
    fn default_dir(self) -> SortDir {
        match self {
            SortColumn::Cpu | SortColumn::Mem => SortDir::Desc,
            SortColumn::Pid | SortColumn::Name | SortColumn::User | SortColumn::Cmd => SortDir::Asc,
        }
    }
}

/// The direction a sort runs in; the sorted header shows it as an arrow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortDir {
    Asc,
    Desc,
}

impl SortDir {
    fn toggled(self) -> SortDir {
        match self {
            SortDir::Asc => SortDir::Desc,
            SortDir::Desc => SortDir::Asc,
        }
    }

    /// The glyph the sorted header carries.
    pub fn arrow(self) -> &'static str {
        match self {
            SortDir::Asc => "▲",
            SortDir::Desc => "▼",
        }
    }
}

/// Order rows by the chosen column — busiest-first for numbers, alphabetical
/// for text — with memory and then pid as tiebreaks so the order never
/// jitters between refreshes. This lives here rather than in the source
/// because display order is the App's business — a source may hand over rows
/// in any order.
fn sort_for_display(rows: &mut [ProcRow], column: SortColumn, dir: SortDir) {
    rows.sort_by(|a, b| {
        let order = match column {
            SortColumn::Pid => a.pid.as_u32().cmp(&b.pid.as_u32()),
            SortColumn::Name => cmp_insensitive(&a.name, &b.name),
            SortColumn::User => cmp_insensitive(&a.user, &b.user),
            SortColumn::Cpu => a.cpu.total_cmp(&b.cpu),
            SortColumn::Mem => a.mem_bytes.cmp(&b.mem_bytes),
            SortColumn::Cmd => cmp_insensitive(&a.cmdline, &b.cmdline),
        };
        let order = if dir == SortDir::Desc {
            order.reverse()
        } else {
            order
        };
        order
            .then_with(|| b.mem_bytes.cmp(&a.mem_bytes))
            .then_with(|| a.pid.as_u32().cmp(&b.pid.as_u32()))
    });
}

/// Case-insensitive ordering for the text columns, without allocating a
/// lowercased copy per comparison.
fn cmp_insensitive(a: &str, b: &str) -> Ordering {
    a.chars()
        .flat_map(char::to_lowercase)
        .cmp(b.chars().flat_map(char::to_lowercase))
}

/// True when a group kill would signal our own process group, which contains
/// `ded` and the shell that launched it. Split out so the rule is testable
/// without depending on which group the test runner happens to be in.
pub fn refuses_group_containing_us(
    scope: KillScope,
    pgid: Option<i32>,
    our_group: Option<i32>,
) -> bool {
    scope == KillScope::Group && pgid.is_some() && pgid == our_group
}

pub struct App {
    /// The current candidate set, already sorted for display.
    rows: Vec<ProcRow>,
    /// Indices into `rows`, in the order they should be shown.
    visible: Vec<usize>,
    selected: usize,
    query: FilterField,

    /// The row awaiting a y/N answer.
    confirm: Option<ProcRow>,
    /// A kill that has been sent and may need escalating.
    pending: Option<PendingKill>,
    /// A kill the user asked for, waiting to be carried out.
    kill_request: Option<ProcRow>,

    message: Option<(String, Level)>,
    should_quit: bool,
    /// Quit once a kill has finished, for one-shot use.
    quit_after_kill: bool,
    /// What to report on the normal terminal after quitting, because the
    /// status line is gone by the time the caller can print anything.
    farewell: Option<String>,

    /// Set when a refresh should be requested immediately.
    force_refresh: bool,
    /// Set when the next snapshot should be applied even while frozen.
    force_next_ingest: bool,
    /// Snapshots withheld because a filter is active.
    stale_rows: Option<Vec<ProcRow>>,
    /// Cleared once the first snapshot lands.
    loading: bool,

    /// The number of body rows the table last had, for pageup/pagedown.
    viewport_rows: usize,
    /// Index of the first visible row, as the table last rendered it. Set by
    /// the UI during draw, so a body click can map to the row it landed on.
    scroll_offset: usize,

    /// What the list is ordered by; busiest-first until a header is clicked.
    sort_column: SortColumn,
    sort_dir: SortDir,

    scope: KillScope,
    first_signal: Sig,
    escalate_after: Duration,
    auto_confirm: bool,

    nucleo: Nucleo<ProcRow>,
    pid_index: HashMap<Pid, usize>,
    /// The haystack text handed to the matcher, by pid. The matcher depends on
    /// nothing else, so when this map is unchanged the next snapshot keeps the
    /// matcher's state instead of restarting it and re-cloning every row.
    haystacks: HashMap<Pid, String>,
    last_query: String,
    last_running: bool,
    rescan: bool,
    notify: Arc<AtomicBool>,
    #[cfg(test)]
    injections: usize,
}

impl App {
    pub fn new(args: &Args, notify: Arc<AtomicBool>) -> Self {
        let flag = Arc::clone(&notify);
        let on_change: Arc<dyn Fn() + Sync + Send> = Arc::new(move || {
            flag.store(true, AtomicOrdering::Relaxed);
        });
        let nucleo = Nucleo::new(Config::DEFAULT, on_change, None, HAYSTACK_COLUMNS);

        Self {
            rows: Vec::new(),
            visible: Vec::new(),
            selected: 0,
            query: FilterField::default(),
            confirm: None,
            pending: None,
            kill_request: None,
            message: Some(("loading processes…".to_string(), Level::Info)),
            should_quit: false,
            quit_after_kill: args.quit_after_kill,
            farewell: None,
            force_refresh: false,
            force_next_ingest: false,
            stale_rows: None,
            loading: true,
            viewport_rows: DEFAULT_PAGE,
            scroll_offset: 0,
            sort_column: SortColumn::Cpu,
            sort_dir: SortDir::Desc,
            scope: args.scope(),
            first_signal: args.signal,
            escalate_after: args.escalate_after(),
            auto_confirm: args.yes,
            nucleo,
            pid_index: HashMap::new(),
            haystacks: HashMap::new(),
            last_query: String::new(),
            last_running: false,
            rescan: false,
            notify,
            #[cfg(test)]
            injections: 0,
        }
    }

    // ---------------------------------------------------------------- access

    pub fn should_quit(&self) -> bool {
        self.should_quit
    }

    pub fn scope(&self) -> KillScope {
        self.scope
    }

    pub fn first_signal(&self) -> Sig {
        self.first_signal
    }

    pub fn escalate_after(&self) -> Duration {
        self.escalate_after
    }

    pub fn message(&self) -> Option<&(String, Level)> {
        self.message.as_ref()
    }

    pub fn query(&self) -> &FilterField {
        &self.query
    }

    pub fn confirm_label(&self) -> Option<String> {
        self.confirm.as_ref().map(|row| row.label())
    }

    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// Total resident memory across the current snapshot, for the panel title.
    pub fn total_mem_bytes(&self) -> u64 {
        self.rows.iter().map(|row| row.mem_bytes).sum()
    }

    pub fn visible_len(&self) -> usize {
        self.visible.len()
    }

    pub fn visible_row(&self, index: usize) -> Option<&ProcRow> {
        let row = *self.visible.get(index)?;
        self.rows.get(row)
    }

    pub fn selected_row(&self) -> Option<&ProcRow> {
        let row = *self.visible.get(self.selected)?;
        self.rows.get(row)
    }

    /// The selection to hand to the table widget.
    pub fn selection(&self) -> Option<usize> {
        (!self.visible.is_empty()).then(|| self.selected.min(self.visible.len() - 1))
    }

    /// True while a filter is active and refreshes are being held back.
    pub fn is_frozen(&self) -> bool {
        !self.query.is_empty()
    }

    /// Whether the matcher is still working through the current query. Only the
    /// tests need this; the UI redraws on `tick`'s return value instead.
    #[cfg(test)]
    pub fn matcher_running(&self) -> bool {
        self.last_running
    }

    /// How many times the matcher has been handed a fresh item set. Only the
    /// tests need this, to prove that unchanged snapshots skip the rebuild.
    #[cfg(test)]
    pub fn injections(&self) -> usize {
        self.injections
    }

    pub fn set_viewport_rows(&mut self, rows: usize) {
        self.viewport_rows = rows.max(1);
    }

    /// The index of the first visible row, as the table last rendered it.
    pub fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    /// Called by the UI with the table's scroll offset after a draw.
    pub fn set_scroll_offset(&mut self, offset: usize) {
        self.scroll_offset = offset;
    }

    /// The current display sort, for the header arrows.
    pub fn sort(&self) -> (SortColumn, SortDir) {
        (self.sort_column, self.sort_dir)
    }

    /// Sort by a clicked column. A new column starts in its default
    /// direction; clicking the sorted column again flips it. Ignored while a
    /// kill confirmation is up: that prompt is modal, and reordering the list
    /// underneath a y/N answer invites a mistake.
    pub fn on_header_click(&mut self, column: SortColumn) {
        if self.confirm.is_some() {
            return;
        }
        if self.sort_column == column {
            self.sort_dir = self.sort_dir.toggled();
        } else {
            self.sort_column = column;
            self.sort_dir = column.default_dir();
        }
        self.resort();
    }

    /// Back to busiest-first — the order the list opens with.
    pub fn reset_sort(&mut self) {
        if self.confirm.is_some() {
            return;
        }
        self.sort_column = SortColumn::Cpu;
        self.sort_dir = SortDir::Desc;
        self.resort();
    }

    /// Re-apply the current sort and let the view rebuild.
    fn resort(&mut self) {
        sort_for_display(&mut self.rows, self.sort_column, self.sort_dir);
        self.pid_index = self
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| (row.pid, index))
            .collect();
        self.rescan = true;
    }

    /// Select the row a body click landed on, by index into the visible list.
    /// Out of range — the click was below the last row — does nothing.
    pub fn select_visible(&mut self, index: usize) {
        if self.confirm.is_some() || index >= self.visible.len() {
            return;
        }
        self.selected = index;
    }

    pub fn set_message(&mut self, text: impl Into<String>, level: Level) {
        self.message = Some((text.into(), level));
    }

    // ------------------------------------------------------------ snapshots

    /// Accept a snapshot from the refresher.
    ///
    /// While a filter is active the rows are withheld so the list cannot shift
    /// under the cursor; clearing the filter, or `ctrl-r`, applies them.
    pub fn ingest(&mut self, rows: Vec<ProcRow>) {
        let force = std::mem::take(&mut self.force_next_ingest);
        if self.is_frozen() && !force {
            self.stale_rows = Some(rows);
            return;
        }
        self.stale_rows = None;
        self.clear_loading();
        if rows == self.rows {
            // Identical processes with identical numbers: nothing to re-sort,
            // re-match, or redraw. The common case on a quiet system, once per
            // interval instead of once per keystroke.
            return;
        }
        self.set_rows(rows);
    }

    /// Drop the initial "loading" message, but leave anything that came after
    /// it alone: a kill result must not be wiped by the next poll.
    fn clear_loading(&mut self) {
        if self.loading {
            self.loading = false;
            self.message = None;
        }
    }

    fn set_rows(&mut self, rows: Vec<ProcRow>) {
        self.rows = rows;
        self.resort();
        // The matcher scores pid + haystack text only. A sweep that changed
        // just cpu and memory numbers leaves that text untouched, so the
        // matcher's state — items, scores, boxcar allocations — stays valid.
        // Rebuilding it here would restart the worker pool and clone every
        // row into it, once per interval, for nothing.
        let haystacks: HashMap<Pid, String> = self
            .rows
            .iter()
            .map(|row| (row.pid, row.haystack()))
            .collect();
        if haystacks != self.haystacks {
            self.haystacks = haystacks;
            self.inject();
        }
        self.rescan = true;
    }

    /// Hand the current rows to the matcher.
    fn inject(&mut self) {
        self.nucleo.restart(true);
        let injector = self.nucleo.injector();
        for row in &self.rows {
            let haystack = row.haystack();
            injector.push(row.clone(), move |_, columns| {
                columns[0] = Utf32String::from(haystack);
            });
        }
        // The item set changed wholesale, so re-apply the pattern from scratch
        // instead of letting the append hint reuse the old items' results.
        self.nucleo.pattern.reparse(
            0,
            &self.last_query,
            CaseMatching::Smart,
            Normalization::Smart,
            false,
        );
        #[cfg(test)]
        {
            self.injections += 1;
        }
    }

    /// Take a fresh snapshot even though a filter is active.
    pub fn request_forced_refresh(&mut self) {
        self.force_refresh = true;
        self.force_next_ingest = true;
    }

    pub fn take_force_refresh(&mut self) -> bool {
        std::mem::take(&mut self.force_refresh)
    }

    // -------------------------------------------------------------- matching

    /// Recompute the display order.
    ///
    /// With no filter the sorted snapshot is shown as-is, and with a filter
    /// nucleo's best-first match order is used, so the top hit is the selection.
    /// A query made only of negations is the exception: nothing is being ranked,
    /// so the display order is kept and rows are merely excluded.
    fn refresh_visible(&mut self) {
        self.rescan = false;

        let next: Vec<usize> = if self.query.is_empty() {
            (0..self.rows.len()).collect()
        } else if self.is_ranked() {
            self.matched_by_score()
        } else {
            self.matched_in_display_order()
        };

        // The matcher works in the background, so the first frame after a
        // keystroke can still be empty. Keep the previous list rather than
        // flashing an empty one; a genuinely empty result replaces it as soon
        // as the matcher reports it has finished.
        let transiently_empty = next.is_empty() && !self.visible.is_empty() && self.last_running;
        if !transiently_empty {
            self.visible = next;
        }
        self.clamp_selection();
    }

    /// True when the query has at least one word that requires a match. A query
    /// of only negations has no score to rank by.
    fn is_ranked(&self) -> bool {
        self.nucleo
            .pattern
            .column_pattern(0)
            .atoms
            .iter()
            .any(|atom| !atom.negative)
    }

    fn matched_by_score(&self) -> Vec<usize> {
        let snapshot = self.nucleo.snapshot();
        let mut matched = Vec::with_capacity(snapshot.matched_item_count() as usize);
        for index in 0..snapshot.matched_item_count() {
            if let Some(item) = snapshot.get_matched_item(index)
                && let Some(&row) = self.pid_index.get(&item.data.pid)
            {
                matched.push(row);
            }
        }
        matched
    }

    fn matched_in_display_order(&self) -> Vec<usize> {
        let snapshot = self.nucleo.snapshot();
        let matched: HashSet<Pid> = (0..snapshot.matched_item_count())
            .filter_map(|index| snapshot.get_matched_item(index).map(|item| item.data.pid))
            .collect();
        (0..self.rows.len())
            .filter(|index| matched.contains(&self.rows[*index].pid))
            .collect()
    }

    fn clamp_selection(&mut self) {
        self.selected = if self.visible.is_empty() {
            0
        } else {
            self.selected.min(self.visible.len() - 1)
        };
    }

    /// Push the filter text into the matcher, if it changed.
    fn sync_query(&mut self) {
        let query = self.query.text().to_string();
        if query == self.last_query {
            return;
        }
        // `append` is a promise that the old text is a prefix of the new one,
        // which lets nucleo skip re-scoring the atoms already matched.
        let append = query.starts_with(&self.last_query);
        self.nucleo
            .pattern
            .reparse(0, &query, CaseMatching::Smart, Normalization::Smart, append);
        self.last_query = query;
        self.rescan = true;
        // A new query starts again from the best match.
        self.selected = 0;

        // Clearing the filter releases whatever was withheld.
        if !self.is_frozen()
            && let Some(rows) = self.stale_rows.take()
        {
            self.clear_loading();
            self.set_rows(rows);
        }
    }

    /// Advance the matcher. Returns true when a redraw is warranted.
    pub fn tick(&mut self) -> bool {
        let status = self.nucleo.tick(TICK_TIMEOUT_MS);
        self.last_running = status.running;
        let notified = self.notify.swap(false, AtomicOrdering::Relaxed);
        let stale = self.rescan;
        if status.changed || stale {
            self.refresh_visible();
        }
        status.changed || notified || stale
    }

    // ----------------------------------------------------------------- input

    pub fn on_key(&mut self, key: KeyEvent) {
        // Ignore key releases and repeats (relevant on Windows terminals).
        if key.kind != KeyEventKind::Press {
            return;
        }
        // Messages are transient: the next keypress clears them.
        self.message = None;

        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

        // While confirming, only the answer matters.
        if self.confirm.is_some() {
            match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => self.answer_confirm(true),
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                    self.answer_confirm(false)
                }
                KeyCode::Char('c') if ctrl => self.should_quit = true,
                _ => {}
            }
            return;
        }

        let page = self.viewport_rows as isize;
        match key.code {
            KeyCode::Char('c') if ctrl => self.should_quit = true,
            KeyCode::Char('u') if ctrl => self.query.clear(),
            KeyCode::Char('r') if ctrl => self.request_forced_refresh(),
            KeyCode::Char('s') if ctrl => self.reset_sort(),
            KeyCode::Char('p') if ctrl => self.move_selection(-1),
            KeyCode::Char('n') if ctrl => self.move_selection(1),
            KeyCode::Up => self.move_selection(-1),
            KeyCode::Down => self.move_selection(1),
            KeyCode::PageUp => self.move_selection(-page),
            KeyCode::PageDown => self.move_selection(page),
            KeyCode::Home => self.query.move_home(),
            KeyCode::End => self.query.move_end(),
            KeyCode::Left => self.query.move_left(),
            KeyCode::Right => self.query.move_right(),
            KeyCode::Backspace => self.query.backspace(),
            KeyCode::Delete => self.query.delete(),
            KeyCode::Enter => self.begin_kill(),
            KeyCode::Esc => {
                if self.query.is_empty() {
                    self.should_quit = true;
                } else {
                    self.query.clear();
                }
            }
            KeyCode::Char(c) if !ctrl => self.query.insert(c),
            _ => {}
        }
        self.sync_query();
    }

    /// Move the selection by `delta` rows. The mouse wheel scrolls through
    /// here too, which is why it is reachable from the event loop.
    pub fn move_selection(&mut self, delta: isize) {
        if self.confirm.is_some() || self.visible.is_empty() {
            return;
        }
        let last = self.visible.len() as isize - 1;
        self.selected = (self.selected as isize + delta).clamp(0, last) as usize;
    }

    // ------------------------------------------------------------------ kill

    fn begin_kill(&mut self) {
        let Some(row) = self.selected_row().cloned() else {
            self.set_message("nothing selected", Level::Error);
            return;
        };
        if let Err(why) = self.check_killable(&row) {
            self.set_message(why, Level::Error);
            return;
        }
        if self.auto_confirm {
            self.kill_request = Some(row);
        } else {
            self.confirm = Some(row);
        }
    }

    fn answer_confirm(&mut self, yes: bool) {
        let row = self.confirm.take();
        match (yes, row) {
            (true, Some(row)) => self.kill_request = Some(row),
            (true, None) => {}
            (false, _) => self.set_message("cancelled", Level::Info),
        }
    }

    /// Refuse the kills that are never what the user meant.
    fn check_killable(&self, row: &ProcRow) -> Result<(), String> {
        if row.pid == own_pid() {
            return Err("refusing to kill ded itself".to_string());
        }
        if row.pid == crate::kill::init_pid() {
            return Err("refusing to kill pid 1 (init)".to_string());
        }
        // A group kill can reach everything in the group, which for a process
        // sharing our group includes this program and the shell that launched
        // it. That is always a mistake, never an intention.
        if refuses_group_containing_us(self.scope, process_group(row.pid), own_group()) {
            return Err("refusing: that process group contains ded and your shell".to_string());
        }
        Ok(())
    }

    pub fn take_kill_request(&mut self) -> Option<ProcRow> {
        self.kill_request.take()
    }

    /// Record the result of signalling a row, and start watching for escalation.
    pub fn record_dispatch(&mut self, row: &ProcRow, targets: Vec<KillTarget>, result: &Dispatch) {
        let level = if result.is_ok() {
            Level::Info
        } else {
            Level::Error
        };
        self.set_message(result.summary(self.first_signal), level);

        self.pending = result.is_ok().then(|| PendingKill {
            targets,
            primary: row.pid,
            label: row.label(),
            sent_at: Instant::now(),
            escalated: false,
        });

        if result.is_ok() {
            // The kill went through, so put the user back in front of the whole
            // list: leaving them filtered to the process they just killed means
            // staring at a one-row table with nothing to do next. Clearing the
            // filter also unfreezes the list.
            self.query.clear();
            self.sync_query();
            // The row should disappear, so fetch and apply a fresh snapshot.
            self.request_forced_refresh();
        }
    }

    pub fn pending_snapshot(&self) -> Option<PendingKill> {
        self.pending.clone()
    }

    pub fn mark_escalated(&mut self, result: &Dispatch) {
        let Some(label) = self.pending.as_mut().map(|pending| {
            pending.escalated = true;
            pending.label.clone()
        }) else {
            return;
        };
        let level = if result.is_ok() {
            Level::Info
        } else {
            Level::Error
        };
        self.set_message(
            format!(
                "{label} ignored {} — {}",
                self.first_signal,
                result.summary(Sig::Kill)
            ),
            level,
        );
        self.request_forced_refresh();

        if result.is_ok() {
            self.finish_one_shot(format!("{label}: killed with KILL"));
        }
    }

    /// The target is gone; stop watching it.
    pub fn mark_exited(&mut self) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        self.set_message(format!("{} exited", pending.label), Level::Info);
        self.finish_one_shot(format!(
            "{}: killed with {}",
            pending.label, self.first_signal
        ));
    }

    /// End a one-shot run, remembering what to report once the terminal is
    /// handed back. Does nothing unless `--quit-after-kill` was given.
    ///
    /// Called only from the two places a dispatched kill finishes, so a failed
    /// kill never reaches it and leaves the error on screen instead.
    fn finish_one_shot(&mut self, report: String) {
        if self.quit_after_kill {
            self.farewell = Some(report);
            self.should_quit = true;
        }
    }

    /// The line to print after the terminal has been restored, if any.
    pub fn take_farewell(&mut self) -> Option<String> {
        self.farewell.take()
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kill::{KillOutcome, Killer};
    use clap::Parser;

    fn app_with(rows: Vec<ProcRow>, extra: &[&str]) -> App {
        let mut argv = vec!["ded"];
        argv.extend_from_slice(extra);
        let args = Args::parse_from(argv);
        let mut app = App::new(&args, Arc::new(AtomicBool::new(false)));
        app.ingest(rows);
        settle(&mut app);
        app
    }

    /// Let the background matcher finish.
    fn settle(app: &mut App) {
        for _ in 0..200 {
            app.tick();
            if !app.matcher_running() {
                break;
            }
        }
    }

    fn row(pid: u32, name: &str, cmdline: &str, cpu: f32) -> ProcRow {
        ProcRow {
            pid: Pid::from_u32(pid),
            name: name.to_string(),
            user: "mmendes".to_string(),
            cpu,
            mem_bytes: 1024 * 1024,
            cmdline: cmdline.to_string(),
        }
    }

    fn sample() -> Vec<ProcRow> {
        // Deliberately in an order that is not the display order, so the sort is
        // actually exercised. Names are chosen not to be fuzzy subsequences of
        // one another.
        vec![
            row(10, "postgres", "postgres -D /var/lib/pg", 12.0),
            row(11, "node", "node server.js", 90.0),
            row(12, "sleep", "sleep 3000", 0.5),
            row(13, "sshd", "sshd -D", 0.1),
        ]
    }

    fn press(app: &mut App, code: KeyCode) {
        app.on_key(KeyEvent::new(code, KeyModifiers::NONE));
        settle(app);
    }

    fn press_ctrl(app: &mut App, c: char) {
        app.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
        settle(app);
    }

    fn type_query(app: &mut App, text: &str) {
        for c in text.chars() {
            app.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        settle(app);
    }

    fn visible_names(app: &App) -> Vec<String> {
        (0..app.visible_len())
            .filter_map(|i| app.visible_row(i).map(|r| r.name.clone()))
            .collect()
    }

    fn visible_pids(app: &App) -> Vec<u32> {
        (0..app.visible_len())
            .filter_map(|i| app.visible_row(i).map(|r| r.pid.as_u32()))
            .collect()
    }

    fn sent(count: usize) -> Dispatch {
        Dispatch {
            sent: count,
            ..Dispatch::default()
        }
    }

    fn denied(count: usize) -> Dispatch {
        Dispatch {
            denied: count,
            ..Dispatch::default()
        }
    }

    #[test]
    fn without_a_filter_the_busiest_process_is_selected() {
        let app = app_with(sample(), &[]);
        assert_eq!(app.visible_len(), 4);
        assert_eq!(app.selected_row().unwrap().name, "node");
    }

    #[test]
    fn typing_filters_and_selects_the_best_match() {
        let mut app = app_with(sample(), &[]);
        type_query(&mut app, "node");
        assert_eq!(visible_names(&app), ["node"]);
        assert_eq!(app.selected_row().unwrap().pid, Pid::from_u32(11));
    }

    #[test]
    fn tokens_all_have_to_match_across_name_and_command_line() {
        // "node" is the process name, "js" appears only in its command line.
        let mut app = app_with(sample(), &[]);
        type_query(&mut app, "node js");
        assert_eq!(visible_names(&app), ["node"]);

        // Every token must match somewhere: "sleep" matches a name, but "js"
        // appears nowhere in that process, so the row is excluded.
        let mut app = app_with(sample(), &[]);
        type_query(&mut app, "sleep js");
        assert_eq!(app.visible_len(), 0);
    }

    /// The operators advertised in `--help` have to actually work.
    #[test]
    fn filter_operators_anchor_negate_and_match_substrings() {
        // `^` anchors to a word start, so it must not match inside "anode".
        let mut app = app_with(
            vec![
                row(1, "anode", "anode", 3.0),
                row(2, "node", "node server.js", 2.0),
            ],
            &[],
        );
        type_query(&mut app, "^node");
        assert_eq!(visible_names(&app), ["node"]);

        // `!` excludes whatever matches the word. Nothing is left to rank by,
        // so the display order survives rather than being shuffled.
        let mut app = app_with(sample(), &[]);
        type_query(&mut app, "!node");
        assert_eq!(visible_names(&app), ["postgres", "sleep", "sshd"]);

        // `'` demands a contiguous substring, where the default is a subsequence.
        let mut app = app_with(
            vec![
                row(1, "postgres", "postgres", 2.0),
                row(2, "sshd", "sshd -D", 1.0),
            ],
            &[],
        );
        type_query(&mut app, "'ssh");
        assert_eq!(visible_names(&app), ["sshd"]);
    }

    #[test]
    fn rows_are_ordered_busiest_first_regardless_of_source_order() {
        let app = app_with(sample(), &[]);
        // The source handed them over unsorted; the App owns display order.
        assert_eq!(visible_names(&app), ["node", "postgres", "sleep", "sshd"]);

        // A tie on CPU falls back to memory, so the order never jitters.
        let tied = vec![
            ProcRow {
                mem_bytes: 1,
                ..row(1, "small", "small", 5.0)
            },
            ProcRow {
                mem_bytes: 999,
                ..row(2, "large", "large", 5.0)
            },
        ];
        let app = app_with(tied, &[]);
        assert_eq!(visible_names(&app), ["large", "small"]);
    }

    #[test]
    fn clicking_a_header_sorts_and_clicking_again_flips() {
        let mut app = app_with(sample(), &[]);
        app.on_header_click(SortColumn::Pid);
        settle(&mut app);
        assert_eq!(app.sort(), (SortColumn::Pid, SortDir::Asc));
        assert_eq!(visible_pids(&app), [10, 11, 12, 13]);

        app.on_header_click(SortColumn::Pid);
        settle(&mut app);
        assert_eq!(app.sort(), (SortColumn::Pid, SortDir::Desc));
        assert_eq!(visible_pids(&app), [13, 12, 11, 10]);
    }

    #[test]
    fn clicking_a_new_column_starts_in_its_default_direction() {
        let mut app = app_with(sample(), &[]);
        app.on_header_click(SortColumn::Pid);
        app.on_header_click(SortColumn::Name);
        settle(&mut app);
        // Text leads with the alphabet.
        assert_eq!(app.sort(), (SortColumn::Name, SortDir::Asc));
        assert_eq!(visible_names(&app), ["node", "postgres", "sleep", "sshd"]);

        // Numbers lead with the busiest end, which is the opening order here.
        app.on_header_click(SortColumn::Cpu);
        settle(&mut app);
        assert_eq!(app.sort(), (SortColumn::Cpu, SortDir::Desc));
        assert_eq!(visible_names(&app), ["node", "postgres", "sleep", "sshd"]);

        // The comparison is case-insensitive: names differing only in case
        // sort together rather than by code point.
        let mixed = vec![row(1, "NODE", "node", 1.0), row(2, "apple", "apple", 2.0)];
        let mut app = app_with(mixed, &[]);
        app.on_header_click(SortColumn::Name);
        settle(&mut app);
        assert_eq!(visible_names(&app), ["apple", "NODE"]);
    }

    #[test]
    fn the_mem_column_sorts_by_memory() {
        let mut app = app_with(sample(), &[]);
        let mut rows = sample();
        // sample() order: postgres(10), node(11), sleep(12), sshd(13).
        rows[0].mem_bytes = 100; // postgres
        rows[1].mem_bytes = 300; // node
        rows[2].mem_bytes = 200; // sleep
        rows[3].mem_bytes = 50; // sshd
        app.ingest(rows);
        settle(&mut app);

        app.on_header_click(SortColumn::Mem);
        settle(&mut app);
        assert_eq!(visible_pids(&app), [11, 12, 10, 13]); // biggest first

        app.on_header_click(SortColumn::Mem);
        settle(&mut app);
        assert_eq!(visible_pids(&app), [13, 10, 12, 11]); // smallest first
    }

    #[test]
    fn ctrl_s_resets_the_sort_to_busiest_first() {
        let mut app = app_with(sample(), &[]);
        app.on_header_click(SortColumn::Name);
        press_ctrl(&mut app, 's');
        assert_eq!(app.sort(), (SortColumn::Cpu, SortDir::Desc));
        assert_eq!(visible_names(&app), ["node", "postgres", "sleep", "sshd"]);
    }

    #[test]
    fn the_sort_survives_a_new_snapshot() {
        let mut app = app_with(sample(), &[]);
        app.on_header_click(SortColumn::Pid);
        settle(&mut app);

        // sshd (13) becomes the busiest process, but the list stays in pid
        // order rather than snapping back to busiest-first.
        let mut fresh = sample();
        fresh[3].cpu = 99.9;
        app.ingest(fresh);
        settle(&mut app);
        assert_eq!(visible_pids(&app), [10, 11, 12, 13]);
    }

    #[test]
    fn a_negation_query_keeps_following_the_display_sort() {
        // cpu desc would be bb, aa, dd, cc; the alphabet says aa, bb, cc, dd.
        let rows = vec![
            row(1, "aa", "aa", 30.0),
            row(2, "bb", "bb", 90.0),
            row(3, "cc", "cc", 10.0),
            row(4, "dd", "dd", 20.0),
        ];
        let mut app = app_with(rows, &[]);
        type_query(&mut app, "!bb");
        assert_eq!(visible_names(&app), ["aa", "dd", "cc"]); // cpu desc

        app.on_header_click(SortColumn::Name);
        settle(&mut app);
        assert_eq!(visible_names(&app), ["aa", "cc", "dd"]); // the alphabet
    }

    #[test]
    fn clicks_and_selection_are_ignored_while_a_kill_is_being_confirmed() {
        let mut app = app_with(sample(), &[]);
        app.on_header_click(SortColumn::Pid);
        settle(&mut app);
        press(&mut app, KeyCode::Enter); // confirm for the selected row

        app.on_header_click(SortColumn::Name); // must be ignored
        app.select_visible(0); // must be ignored
        assert_eq!(app.sort(), (SortColumn::Pid, SortDir::Asc));
        assert!(app.confirm_label().is_some(), "the prompt stays up");
    }

    #[test]
    fn selection_is_clamped_when_the_list_shrinks() {
        let mut app = app_with(sample(), &[]);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        assert_eq!(app.selected_row().unwrap().name, "sleep");

        // Narrowing resets to the best match rather than an out-of-range index.
        type_query(&mut app, "node");
        assert_eq!(app.selected, 0);
        assert_eq!(app.selected_row().unwrap().name, "node");
    }

    #[test]
    fn arrows_move_and_clamp_at_both_ends() {
        let mut app = app_with(sample(), &[]);
        press(&mut app, KeyCode::Up);
        assert_eq!(app.selected, 0);
        for _ in 0..10 {
            press(&mut app, KeyCode::Down);
        }
        assert_eq!(app.selected, app.visible_len() - 1);
    }

    #[test]
    fn a_query_that_matches_nothing_selects_nothing() {
        let mut app = app_with(sample(), &[]);
        type_query(&mut app, "zzzzzz");
        assert_eq!(app.visible_len(), 0);
        assert!(app.selected_row().is_none());
        assert!(app.selection().is_none());
    }

    #[test]
    fn refreshes_are_withheld_while_filtering_and_released_on_clear() {
        let mut app = app_with(sample(), &[]);
        type_query(&mut app, "node");
        assert!(app.is_frozen());

        // A snapshot arriving mid-query must not disturb the visible rows.
        app.ingest(vec![row(99, "brand-new", "brand-new", 99.0)]);
        assert_eq!(visible_names(&app), ["node"]);

        // Clearing the filter releases it.
        press_ctrl(&mut app, 'u');
        assert!(!app.is_frozen());
        settle(&mut app);
        assert!(visible_names(&app).contains(&"brand-new".to_string()));
    }

    #[test]
    fn an_identical_snapshot_is_dropped_entirely() {
        let mut app = app_with(sample(), &[]);
        let injections = app.injections();
        app.ingest(sample());
        settle(&mut app);
        // Nothing was rebuilt and nothing was disturbed.
        assert_eq!(app.injections(), injections);
        assert_eq!(app.visible_len(), 4);
        assert_eq!(app.selected_row().unwrap().name, "node");
    }

    #[test]
    fn a_snapshot_that_only_changes_numbers_keeps_the_matcher() {
        let mut app = app_with(sample(), &[]);
        let injections = app.injections();

        // Same pid, same name and command line, different cpu: the matcher has
        // nothing to redo, but the new number must be live on screen.
        let mut bumped = sample();
        bumped[0].cpu = 50.0; // postgres
        app.ingest(bumped);
        settle(&mut app);

        assert_eq!(app.injections(), injections, "text unchanged, no rebuild");
        let postgres = (0..app.visible_len())
            .find_map(|i| app.visible_row(i).filter(|r| r.name == "postgres"))
            .expect("postgres still visible");
        assert_eq!(postgres.cpu, 50.0);
    }

    #[test]
    fn a_text_change_rebuilds_the_matcher() {
        let mut app = app_with(sample(), &[]);
        let injections = app.injections();

        let mut renamed = sample();
        renamed[0].cmdline = "postgres -D /elsewhere".to_string();
        app.ingest(renamed);
        settle(&mut app);

        assert_eq!(app.injections(), injections + 1);
        let postgres = (0..app.visible_len())
            .find_map(|i| app.visible_row(i).filter(|r| r.name == "postgres"))
            .expect("postgres still visible");
        assert!(postgres.cmdline.contains("/elsewhere"));
    }

    #[test]
    fn ctrl_r_applies_a_snapshot_even_while_frozen() {
        let mut app = app_with(sample(), &[]);
        type_query(&mut app, "node");
        press_ctrl(&mut app, 'r');
        app.ingest(vec![row(99, "node", "node other.js", 99.0)]);
        settle(&mut app);
        // The forced snapshot replaced the rows, so the old node is gone.
        assert_eq!(app.selected_row().unwrap().pid, Pid::from_u32(99));
    }

    #[test]
    fn enter_asks_for_confirmation_by_default() {
        let mut app = app_with(sample(), &[]);
        type_query(&mut app, "sleep");
        press(&mut app, KeyCode::Enter);

        assert!(app.confirm_label().is_some());
        assert!(
            app.take_kill_request().is_none(),
            "must not kill before the answer"
        );

        // "n" cancels.
        press(&mut app, KeyCode::Char('n'));
        assert!(app.confirm_label().is_none());
        assert!(app.take_kill_request().is_none());
    }

    #[test]
    fn confirming_requests_the_kill() {
        let mut app = app_with(sample(), &[]);
        type_query(&mut app, "sleep");
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('y'));

        let requested = app.take_kill_request().expect("a kill should be requested");
        assert_eq!(requested.pid, Pid::from_u32(12));
        assert!(app.confirm_label().is_none());
        // Only once.
        assert!(app.take_kill_request().is_none());
    }

    #[test]
    fn yes_flag_skips_the_prompt() {
        let mut app = app_with(sample(), &["-y"]);
        type_query(&mut app, "sleep");
        press(&mut app, KeyCode::Enter);

        assert!(app.confirm_label().is_none());
        assert_eq!(app.take_kill_request().unwrap().pid, Pid::from_u32(12));
    }

    #[test]
    fn refuses_to_kill_itself() {
        let me = own_pid();
        let mut app = app_with(vec![row(me.as_u32(), "ded", "ded", 99.0)], &["-y"]);
        press(&mut app, KeyCode::Enter);
        assert!(app.take_kill_request().is_none());
        assert!(app.message().unwrap().0.contains("ded itself"));
    }

    #[test]
    fn refuses_to_kill_pid_one() {
        let mut app = app_with(vec![row(1, "launchd", "/sbin/launchd", 99.0)], &["-y"]);
        press(&mut app, KeyCode::Enter);
        assert!(app.take_kill_request().is_none());
        assert!(app.message().unwrap().0.contains("pid 1"));
    }

    #[test]
    fn refuses_a_group_kill_of_our_own_process() {
        // Our own pid is in our own group, so --group must refuse it. The self
        // check fires first here; the group rule is covered separately below.
        let me = own_pid();
        let mut app = app_with(
            vec![row(me.as_u32(), "ded", "ded", 99.0)],
            &["-y", "--group"],
        );
        press(&mut app, KeyCode::Enter);
        assert!(app.take_kill_request().is_none());
    }

    #[test]
    fn a_group_kill_is_refused_only_when_it_would_take_our_group() {
        assert!(refuses_group_containing_us(
            KillScope::Group,
            Some(7),
            Some(7)
        ));
        assert!(!refuses_group_containing_us(
            KillScope::Group,
            Some(8),
            Some(7)
        ));
        // The pid scope never has this problem.
        assert!(!refuses_group_containing_us(
            KillScope::Pid,
            Some(7),
            Some(7)
        ));
        // Unknown group ids must not be read as a match.
        assert!(!refuses_group_containing_us(KillScope::Group, None, None));
    }

    #[test]
    fn messages_are_cleared_by_the_next_keypress() {
        let mut app = app_with(vec![row(1, "launchd", "/sbin/launchd", 99.0)], &["-y"]);
        press(&mut app, KeyCode::Enter);
        assert!(app.message().is_some());
        press(&mut app, KeyCode::Char('x'));
        assert!(app.message().is_none());
    }

    #[test]
    fn esc_clears_the_filter_then_quits() {
        let mut app = app_with(sample(), &[]);
        type_query(&mut app, "node");
        press(&mut app, KeyCode::Esc);
        assert!(!app.should_quit());
        assert_eq!(app.query().text(), "");

        press(&mut app, KeyCode::Esc);
        assert!(app.should_quit());
    }

    #[test]
    fn ctrl_c_quits() {
        let mut app = app_with(sample(), &[]);
        press_ctrl(&mut app, 'c');
        assert!(app.should_quit());
    }

    #[test]
    fn the_filter_cursor_edits_at_the_right_place() {
        let mut field = FilterField::default();
        for c in "abcd".chars() {
            field.insert(c);
        }
        field.move_left();
        field.move_left();
        field.insert('X');
        assert_eq!(field.text(), "abXcd");
        field.backspace();
        assert_eq!(field.text(), "abcd");
        field.delete();
        assert_eq!(field.text(), "abd");
        field.move_home();
        field.delete();
        assert_eq!(field.text(), "bd");
    }

    #[test]
    fn the_filter_cursor_handles_multibyte_names() {
        let mut field = FilterField::default();
        for c in "héllo".chars() {
            field.insert(c);
        }
        // Deleting back over a multi-byte character must not panic.
        field.backspace();
        field.backspace();
        assert_eq!(field.text(), "hél");
        field.move_home();
        field.insert('ü');
        assert_eq!(field.text(), "ühél");
        let (before, at, after) = field.parts();
        assert_eq!(
            (before.as_str(), at, after.as_str()),
            ("ü", Some('h'), "él")
        );
    }

    #[test]
    fn parts_splits_around_the_cursor() {
        let mut field = FilterField::default();
        for c in "abc".chars() {
            field.insert(c);
        }
        field.move_left();
        assert_eq!(field.parts(), ("ab".to_string(), Some('c'), String::new()));
        field.move_end();
        assert_eq!(field.parts(), ("abc".to_string(), None, String::new()));
    }

    #[test]
    fn a_successful_dispatch_starts_watching_for_escalation() {
        let mut app = app_with(sample(), &["-y"]);
        let target = app.selected_row().unwrap().clone();
        let result = sent(1);
        app.record_dispatch(&target, vec![KillTarget::Pid(target.pid)], &result);

        let pending = app.pending_snapshot().expect("should be pending");
        assert_eq!(pending.primary, target.pid);
        assert!(!pending.escalated);
        // A kill in flight asks for a fresh snapshot so the row disappears.
        assert!(app.take_force_refresh());
    }

    #[test]
    fn a_failed_dispatch_does_not_watch_for_escalation() {
        let mut app = app_with(sample(), &["-y"]);
        let target = app.selected_row().unwrap().clone();
        let result = denied(1);
        app.record_dispatch(&target, vec![KillTarget::Pid(target.pid)], &result);

        assert!(app.pending_snapshot().is_none());
        assert_eq!(app.message().unwrap().1, Level::Error);
        assert!(!app.take_force_refresh());
    }

    #[test]
    fn escalation_marks_the_kill_and_refreshes() {
        let mut app = app_with(sample(), &["-y"]);
        let target = app.selected_row().unwrap().clone();
        let result = sent(1);
        app.record_dispatch(&target, vec![KillTarget::Pid(target.pid)], &result);
        let _ = app.take_force_refresh();

        let escalated = sent(1);
        app.mark_escalated(&escalated);

        assert!(app.pending_snapshot().unwrap().escalated);
        assert!(app.message().unwrap().0.contains("KILL"));
        assert!(app.take_force_refresh());
    }

    #[test]
    fn a_departed_target_clears_the_pending_kill() {
        let mut app = app_with(sample(), &["-y"]);
        let target = app.selected_row().unwrap().clone();
        let result = sent(1);
        app.record_dispatch(&target, vec![KillTarget::Pid(target.pid)], &result);
        let _ = app.take_force_refresh();

        app.mark_exited();
        assert!(app.pending_snapshot().is_none());
        assert!(app.message().unwrap().0.contains("exited"));
    }

    #[test]
    fn loading_message_clears_once_rows_arrive() {
        let args = Args::parse_from(["ded"]);
        let mut app = App::new(&args, Arc::new(AtomicBool::new(false)));
        assert!(app.is_loading());
        app.ingest(sample());
        assert!(!app.is_loading());
        assert!(app.message().is_none());
    }

    #[test]
    fn a_successful_kill_clears_the_filter_but_keeps_the_report() {
        let mut app = app_with(sample(), &["-y"]);
        type_query(&mut app, "sleep");
        assert!(app.is_frozen());
        let target = app.selected_row().unwrap().clone();

        app.record_dispatch(&target, vec![KillTarget::Pid(target.pid)], &sent(1));
        settle(&mut app);

        // Back in front of the whole list rather than the row just killed.
        assert_eq!(app.query().text(), "");
        assert!(!app.is_frozen());
        assert_eq!(app.visible_len(), 4);
        // Clearing the filter must not wipe the result the user needs to read.
        assert!(app.message().is_some(), "the kill report should survive");
    }

    #[test]
    fn a_failed_kill_leaves_the_filter_alone() {
        let mut app = app_with(sample(), &["-y"]);
        type_query(&mut app, "sleep");
        let target = app.selected_row().unwrap().clone();

        app.record_dispatch(&target, vec![KillTarget::Pid(target.pid)], &denied(1));
        settle(&mut app);

        // Nothing happened, so the user keeps their place and the error.
        assert_eq!(app.query().text(), "sleep");
        assert!(app.is_frozen());
    }

    #[test]
    fn one_shot_waits_for_the_process_then_quits_with_a_report() {
        let mut app = app_with(sample(), &["-y", "--quit-after-kill"]);
        let target = app.selected_row().unwrap().clone();
        app.record_dispatch(&target, vec![KillTarget::Pid(target.pid)], &sent(1));

        // Sending the signal is not the same as the process being gone.
        assert!(!app.should_quit(), "must not quit before it has died");
        assert!(app.take_farewell().is_none());

        app.mark_exited();
        assert!(app.should_quit());
        let report = app.take_farewell().expect("a report for the shell");
        assert!(report.contains("killed"), "{report}");
        assert!(report.contains(&target.pid.to_string()), "{report}");
    }

    #[test]
    fn one_shot_quits_once_it_has_escalated() {
        let mut app = app_with(sample(), &["-y", "--quit-after-kill"]);
        let target = app.selected_row().unwrap().clone();
        app.record_dispatch(&target, vec![KillTarget::Pid(target.pid)], &sent(1));

        // Nothing further can be attempted once KILL has been sent, so waiting
        // for the process to be reaped could hang on a zombie.
        app.mark_escalated(&sent(1));
        assert!(app.should_quit());
        assert!(app.take_farewell().unwrap().contains("KILL"));
    }

    #[test]
    fn one_shot_does_not_quit_when_the_kill_never_landed() {
        let mut app = app_with(sample(), &["-y", "--quit-after-kill"]);
        let target = app.selected_row().unwrap().clone();

        app.record_dispatch(&target, vec![KillTarget::Pid(target.pid)], &denied(1));
        assert!(!app.should_quit(), "the error is the useful output");
        assert!(app.take_farewell().is_none());

        // And a failed escalation is no better.
        let mut app = app_with(sample(), &["-y", "--quit-after-kill"]);
        app.record_dispatch(&target, vec![KillTarget::Pid(target.pid)], &sent(1));
        app.mark_escalated(&denied(1));
        assert!(!app.should_quit(), "the KILL never landed either");
    }

    #[test]
    fn a_normal_run_stays_open_after_a_kill() {
        let mut app = app_with(sample(), &["-y"]);
        let target = app.selected_row().unwrap().clone();
        app.record_dispatch(&target, vec![KillTarget::Pid(target.pid)], &sent(1));

        app.mark_exited();
        assert!(!app.should_quit());
        assert!(app.take_farewell().is_none());
    }

    /// A killer that never touches a real process, to prove the app only asks
    /// the trait for what it needs.
    struct NullKiller;

    impl Killer for NullKiller {
        fn resolve(&mut self, pid: Pid, _scope: KillScope) -> Vec<KillTarget> {
            vec![KillTarget::Pid(pid)]
        }
        fn signal(&mut self, _target: KillTarget, _sig: Sig) -> KillOutcome {
            KillOutcome::Sent
        }
        fn is_alive(&mut self, _pid: Pid) -> bool {
            false
        }
    }

    #[test]
    fn a_kill_request_resolves_through_the_killer_trait() {
        let mut app = app_with(sample(), &["-y"]);
        let requested = {
            press(&mut app, KeyCode::Enter);
            app.take_kill_request().unwrap()
        };
        let mut killer = NullKiller;
        let targets = killer.resolve(requested.pid, app.scope());
        assert_eq!(targets, vec![KillTarget::Pid(requested.pid)]);
    }
}
