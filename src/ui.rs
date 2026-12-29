//! Rendering. A pure function of `App` to the screen.
//!
//! The look borrows from btop: a rounded panel whose border carries the live
//! stats, load meters drawn with block characters and coloured as they climb,
//! and a key-hint bar along the bottom. Anything decorative is dropped on a
//! small terminal so the process list keeps as much room as possible.

use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Cell, HighlightSpacing, Paragraph, Row, Scrollbar, ScrollbarOrientation,
    ScrollbarState, Table, TableState,
};

use crate::app::{App, Level, SortColumn, SortDir};
use crate::proc::ProcRow;

/// Used for the things that are alive: the prompt, the header, the keys.
const ACCENT: Color = Color::Cyan;

/// How many cells wide a load meter is.
const METER_WIDTH: usize = 6;

/// The selection marker plus its space. The column is always reserved, so the
/// table never shifts as the selection moves.
const SYMBOL_WIDTH: u16 = 2;

/// Blank cells between columns. The table defaults to this too, but it is
/// stated explicitly because the column width maths below depends on it.
const COLUMN_SPACING: u16 = 1;

/// Below these heights parts of the frame are dropped, so a short terminal
/// still shows processes rather than furniture.
const MIN_HEIGHT_FOR_BORDER: u16 = 10;
const MIN_HEIGHT_FOR_DETAIL: u16 = 12;

/// Below these widths the optional columns go, rather than squeezing the
/// command line out of existence.
const MIN_WIDTH_FOR_USER: u16 = 72;
const MIN_WIDTH_FOR_MEM: u16 = 60;

/// The cheapest way to make a terminal look busy is to fill it with chrome.
/// These hints are the only thing that should ever appear when nothing is
/// happening.
const HINTS: [(&str, &str); 6] = [
    ("↑↓", "select"),
    ("enter", "kill"),
    ("esc", "clear"),
    ("^R", "refresh"),
    ("^S", "reset sort"),
    ("^C", "quit"),
];

fn dim() -> Style {
    Style::new().add_modifier(Modifier::DIM)
}

/// Which optional columns fit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Columns {
    user: bool,
    mem: bool,
}

fn columns_for(width: u16) -> Columns {
    Columns {
        user: width >= MIN_WIDTH_FOR_USER,
        mem: width >= MIN_WIDTH_FOR_MEM,
    }
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    let bordered = area.height >= MIN_HEIGHT_FOR_BORDER && area.width >= 40;
    let detailed = area.height >= MIN_HEIGHT_FOR_DETAIL;

    let mut heights = vec![Constraint::Min(3)];
    if detailed {
        heights.push(Constraint::Length(1));
    }
    heights.push(Constraint::Length(1)); // filter
    heights.push(Constraint::Length(1)); // status
    let chunks = Layout::vertical(heights).split(area);

    let mut next = 0;
    draw_table(frame, app, chunks[next], bordered);
    next += 1;
    if detailed {
        draw_detail(frame, app, chunks[next]);
        next += 1;
    }
    draw_filter(frame, app, chunks[next]);
    next += 1;
    draw_status(frame, app, chunks[next]);
}

fn draw_table(frame: &mut Frame, app: &mut App, area: Rect, bordered: bool) {
    let block = bordered.then(|| {
        Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(Color::DarkGray))
            .title_top(Line::from(vec![
                Span::styled("─ ", Style::new().fg(Color::DarkGray)),
                Span::styled("ded ", Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)),
            ]))
            // btop puts live stats in the border; so do we.
            .title_top(
                Line::from(Span::styled(
                    format!(
                        " {} procs · {} ",
                        app.row_count(),
                        human_bytes(app.total_mem_bytes())
                    ),
                    Style::new().fg(Color::DarkGray),
                ))
                .right_aligned(),
            )
    });

    let inner = match &block {
        Some(block) => block.inner(area),
        None => area,
    };
    if let Some(block) = block {
        frame.render_widget(block, area);
    }

    // The header takes one row; pageup/pagedown move by what is left.
    let body_rows = inner.height.saturating_sub(1) as usize;
    app.set_viewport_rows(body_rows);

    // A long list gets a scrollbar down its right edge, which costs the command
    // column one cell. Only paid for when there is something to scroll.
    let scrolling = app.visible_len() > body_rows;
    let table_area = if scrolling {
        Rect {
            width: inner.width.saturating_sub(1),
            ..inner
        }
    } else {
        inner
    };

    let columns = columns_for(table_area.width);
    // Ask the layout engine for the width the command column will actually get,
    // so its text can be cut with an ellipsis rather than mid-word.
    let command_width = command_width(table_area.width.saturating_sub(SYMBOL_WIDTH), columns);
    let rows: Vec<Row> = (0..app.visible_len())
        .filter_map(|index| app.visible_row(index))
        .map(|row| row_of(row, columns, command_width))
        .collect();

    let table = Table::new(rows, widths(columns))
        .header(header_row(columns, app.sort()))
        .column_spacing(COLUMN_SPACING)
        .row_highlight_style(Style::new().add_modifier(Modifier::REVERSED | Modifier::BOLD))
        .highlight_symbol("▸ ")
        // Always reserve the symbol column, so the table never shifts sideways
        // as the selection appears and disappears.
        .highlight_spacing(HighlightSpacing::Always);

    let mut state = TableState::default().with_selected(app.selection());
    frame.render_stateful_widget(table, table_area, &mut state);
    // The offset is only known after rendering; body clicks map through it.
    app.set_scroll_offset(state.offset());

    if scrolling {
        // `offset` is only known once the table has been rendered above.
        let mut bar = ScrollbarState::new(app.visible_len()).position(state.offset());
        frame.render_stateful_widget(
            Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .style(Style::new().fg(Color::DarkGray))
                .begin_symbol(None)
                .end_symbol(None),
            Rect {
                x: inner.x + inner.width.saturating_sub(1),
                y: inner.y + 1,
                width: 1,
                height: inner.height.saturating_sub(1),
            },
            &mut bar,
        );
    }
}

fn widths(columns: Columns) -> Vec<Constraint> {
    let mut widths = vec![
        Constraint::Length(6),  // pid
        Constraint::Length(18), // name
    ];
    if columns.user {
        widths.push(Constraint::Length(10));
    }
    widths.push(Constraint::Length(6 + METER_WIDTH as u16)); // cpu value + meter
    if columns.mem {
        widths.push(Constraint::Length(8));
    }
    widths.push(Constraint::Min(12)); // command
    widths
}

fn header_row(columns: Columns, sort: (SortColumn, SortDir)) -> Row<'static> {
    let labels = column_order(columns)
        .into_iter()
        .map(|column| Cell::from(header_label(column, sort)))
        .collect::<Vec<_>>();

    Row::new(labels).style(
        Style::new()
            .fg(ACCENT)
            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
    )
}

/// The columns in display order — the same order `widths` lays them out in.
fn column_order(columns: Columns) -> Vec<SortColumn> {
    let mut order = vec![SortColumn::Pid, SortColumn::Name];
    if columns.user {
        order.push(SortColumn::User);
    }
    order.push(SortColumn::Cpu);
    if columns.mem {
        order.push(SortColumn::Mem);
    }
    order.push(SortColumn::Cmd);
    order
}

/// The header text for one column, with a direction arrow on the sorted one.
fn header_label(column: SortColumn, sort: (SortColumn, SortDir)) -> String {
    let base = match column {
        SortColumn::Pid => "PID",
        SortColumn::Name => "NAME",
        SortColumn::User => "USER",
        SortColumn::Cpu => "CPU%",
        SortColumn::Mem => "MEM",
        SortColumn::Cmd => "COMMAND",
    };
    if column == sort.0 {
        format!("{base} {}", sort.1.arrow())
    } else {
        base.to_string()
    }
}

fn row_of(row: &ProcRow, columns: Columns, command_width: usize) -> Row<'static> {
    // The table puts a blank cell between columns, so cells carry no padding of
    // their own.
    let mut cells = vec![Cell::new(row.pid.to_string()), Cell::new(row.name.clone())];
    if columns.user {
        cells.push(Cell::new(row.user.clone()));
    }
    cells.push(cpu_cell(row.cpu));
    if columns.mem {
        cells.push(Cell::new(format!("{:>7}", human_bytes(row.mem_bytes))));
    }
    cells.push(Cell::new(truncate(&row.cmdline, command_width)));
    Row::new(cells)
}

/// How wide the command column will be, asked of the layout engine rather
/// than recomputed by hand, so it stays right if the columns change.
fn command_width(available: u16, columns: Columns) -> usize {
    // Mirror what the table does: the same constraints, with the inter-column
    // spacing between them.
    let mut probe = Vec::new();
    for (index, width) in widths(columns).into_iter().enumerate() {
        if index > 0 {
            probe.push(Constraint::Length(COLUMN_SPACING));
        }
        probe.push(width);
    }
    Layout::horizontal(probe)
        .split(Rect::new(0, 0, available, 1))
        .last()
        .map_or(0, |area| area.width as usize)
}

// ── Mouse hit-testing ───────────────────────────────────────────────────────
//
// Pure geometry questions about the frame the UI drew, answered with the same
// maths `draw_table` renders with — block inset, scrollbar, the reserved
// selection-symbol column, and ratatui's own column split — so a click maps
// to exactly what it visually sits on.

/// The table's geometry as `draw_table` derived it: the inner (post-border)
/// area, the area the table itself rendered into, and the visible columns.
fn table_geometry(app: &App, area: Rect) -> Option<(Rect, Rect, Columns)> {
    let bordered = area.height >= MIN_HEIGHT_FOR_BORDER && area.width >= 40;
    let inner = if bordered {
        Rect {
            x: area.x + 1,
            y: area.y + 1,
            width: area.width.saturating_sub(2),
            height: area.height.saturating_sub(2),
        }
    } else {
        area
    };
    if inner.width == 0 || inner.height == 0 {
        return None;
    }
    // The scrollbar column, exactly as `draw_table` reserves it.
    let body_rows = inner.height.saturating_sub(1) as usize;
    let scrolling = app.visible_len() > body_rows;
    let table_area = if scrolling {
        Rect {
            width: inner.width.saturating_sub(1),
            ..inner
        }
    } else {
        inner
    };
    Some((inner, table_area, columns_for(table_area.width)))
}

/// Which sort column a click landed on, when it landed on the header row.
pub fn header_column_at(app: &App, area: Rect, x: u16, y: u16) -> Option<SortColumn> {
    let (inner, table_area, columns) = table_geometry(app, area)?;
    if y != inner.y {
        return None; // the header is the first row inside the border
    }
    // The selection-symbol column is always reserved (`HighlightSpacing::Always`),
    // and the columns split the rest exactly as ratatui's table does.
    let columns_area = Rect {
        x: table_area.x + SYMBOL_WIDTH,
        width: table_area.width.saturating_sub(SYMBOL_WIDTH),
        ..table_area
    };
    let rects = Layout::horizontal(widths(columns))
        .flex(Flex::Start)
        .spacing(COLUMN_SPACING)
        .split(columns_area);
    rects
        .iter()
        .zip(column_order(columns))
        .find_map(|(rect, column)| (x >= rect.x && x < rect.x + rect.width).then_some(column))
}

/// The visible-list index of the row a click landed on, when it landed in the
/// table body. Below the last row is none, not the last row.
pub fn body_row_at(app: &App, area: Rect, x: u16, y: u16) -> Option<usize> {
    let (inner, _, _) = table_geometry(app, area)?;
    if x < inner.x || x >= inner.x + inner.width {
        return None;
    }
    let body_y = y.checked_sub(inner.y + 1)?; // rows start under the header
    let index = app.scroll_offset() + body_y as usize;
    (index < app.visible_len()).then_some(index)
}

/// Cut to `width` cells, marking the cut with an ellipsis so it reads as
/// deliberate rather than as a bug.
///
/// Counts characters rather than display columns: process names and command
/// lines are overwhelmingly single-width, and being a cell out on a wide
/// character costs nothing here.
fn truncate(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_string();
    }
    let mut cut: String = text.chars().take(width.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// The CPU value followed by a meter, coloured by how hard the process is
/// working. The meter is what makes the table scannable: the busy process is
/// the long bright one, without having to read any numbers.
fn cpu_cell(cpu: f32) -> Cell<'static> {
    let (filled, track) = meter(cpu, METER_WIDTH);
    Cell::new(Line::from(vec![
        Span::raw(format!("{cpu:>5.1} ")),
        Span::styled(filled, Style::new().fg(load_colour(cpu))),
        Span::styled(track, Style::new().fg(Color::DarkGray)),
    ]))
}

/// A fixed-width meter: whole blocks, then an eighth-block for the remainder,
/// over a faint track. Always exactly `width` characters.
fn meter(value: f32, width: usize) -> (String, String) {
    const EIGHTHS: [char; 8] = ['▏', '▎', '▍', '▌', '▋', '▊', '▉', '█'];
    // CPU can exceed 100% on a multi-core machine; the meter is capped.
    let ratio = (value / 100.0).clamp(0.0, 1.0);
    let eighths = (ratio * width as f32 * 8.0).round() as usize;
    let (whole, remainder) = (eighths / 8, eighths % 8);

    let mut filled = String::new();
    for _ in 0..whole.min(width) {
        filled.push('█');
    }
    if whole < width && remainder > 0 {
        filled.push(EIGHTHS[remainder - 1]);
    }
    let track = "░".repeat(width - filled.chars().count());
    (filled, track)
}

/// Green through red as load climbs, the way btop colours its meters.
fn load_colour(value: f32) -> Color {
    if value >= 60.0 {
        Color::Red
    } else if value >= 25.0 {
        Color::Yellow
    } else {
        Color::Green
    }
}

/// A strip describing the selection, including the command line the table had
/// to truncate.
fn draw_detail(frame: &mut Frame, app: &App, area: Rect) {
    let line = match app.selected_row() {
        Some(row) => {
            let mut spans = vec![
                Span::styled(
                    format!(" {} ", row.pid),
                    Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
                ),
                Span::styled("· ", dim()),
                Span::styled(format!("{} ", row.user), dim()),
                Span::styled("· ", dim()),
                Span::styled(
                    format!("{:.1}% cpu ", row.cpu),
                    Style::new().fg(load_colour(row.cpu)),
                ),
                Span::styled("· ", dim()),
                Span::styled(format!("{} ", human_bytes(row.mem_bytes)), dim()),
                Span::styled("· ", dim()),
            ];
            spans.push(Span::styled(
                row.cmdline.clone(),
                Style::new().fg(Color::Gray),
            ));
            Line::from(spans)
        }
        None => Line::from(Span::styled(" no process selected", dim())),
    };
    frame.render_widget(Paragraph::new(line), area);
}

fn draw_filter(frame: &mut Frame, app: &App, area: Rect) {
    let chunks = Layout::horizontal([Constraint::Min(16), Constraint::Length(22)]).split(area);

    let (before, at, after) = app.query().parts();
    let cursor = match at {
        Some(c) => Span::styled(c.to_string(), Style::new().add_modifier(Modifier::REVERSED)),
        None => Span::styled(" ", Style::new().add_modifier(Modifier::REVERSED)),
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("❯ ", Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)),
            Span::raw(before),
            cursor,
            Span::raw(after),
            // An empty prompt is a mystery on first run; say what it is for,
            // and stop saying it the moment there is a query to show.
            if app.query().is_empty() {
                Span::styled("  type to filter", dim())
            } else {
                Span::raw("")
            },
        ])),
        chunks[0],
    );

    // Match count, and a marker when the list is being held still on purpose.
    let mut right = if app.is_loading() {
        "loading…".to_string()
    } else {
        format!("{}/{}", app.visible_len(), app.row_count())
    };
    if app.is_frozen() {
        right.push_str(" · frozen");
    }
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(right, dim())).right_aligned()),
        chunks[1],
    );
}

fn draw_status(frame: &mut Frame, app: &App, area: Rect) {
    let line = match app.confirm_label() {
        Some(label) => Line::from(vec![
            Span::styled(
                " kill ",
                Style::new()
                    .fg(Color::Black)
                    .bg(Color::Red)
                    .add_modifier(Modifier::BOLD),
            ),
            // The badge already carries its own padding, so the label follows it
            // directly: `kill 4821 node? [y/N]`.
            Span::styled(label, Style::new().add_modifier(Modifier::BOLD)),
            Span::raw("? "),
            Span::styled(
                "[y/N]",
                Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),
            ),
        ]),
        None => match app.message() {
            Some((text, level)) => {
                let (glyph, style) = match level {
                    Level::Error => ("✗", Style::new().fg(Color::Red)),
                    Level::Info => ("✓", Style::new().fg(Color::Green)),
                };
                Line::from(vec![
                    Span::styled(format!(" {glyph} "), style.add_modifier(Modifier::BOLD)),
                    Span::styled(text.clone(), style),
                ])
            }
            None => key_hints(),
        },
    };
    frame.render_widget(Paragraph::new(line), area);
}

/// The keys brighter than the actions they perform, as btop's footer does.
fn key_hints() -> Line<'static> {
    let mut spans = Vec::new();
    for (index, (key, action)) in HINTS.iter().enumerate() {
        if index > 0 {
            spans.push(Span::styled("  ·  ", dim()));
        }
        spans.push(Span::styled(
            *key,
            Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(format!(" {action}"), dim()));
    }
    Line::from(spans)
}

fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "K", "M", "G", "T"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes}B")
    } else {
        format!("{value:.1}{}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::Args;
    use clap::Parser;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use sysinfo::Pid;

    /// Render the UI to a string, so the layout can be asserted on directly
    /// instead of being taken on trust.
    fn render(app: &mut App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
        terminal.draw(|frame| draw(frame, app)).expect("draw");
        let buffer = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                out.push_str(buffer.cell((x, y)).map_or(" ", |cell| cell.symbol()));
            }
            out.push('\n');
        }
        out
    }

    /// Let the background matcher finish, the way `app_with` does after ingest.
    fn settle(app: &mut App) {
        for _ in 0..200 {
            app.tick();
            if !app.matcher_running() {
                break;
            }
        }
    }

    /// A table fuller than `sample`, so the README frames look like a real
    /// session. The busiest row is the `node server.js` process the story
    /// in the Usage section kills.
    fn busy() -> Vec<ProcRow> {
        vec![
            row(
                4821,
                "node",
                "node server.js --port 3000",
                98.3,
                1_288_490_188,
            ),
            row(
                4830,
                "postgres",
                "postgres -D /var/lib/pg",
                34.1,
                858_993_459,
            ),
            row(
                700,
                "WindowServer",
                "/System/Library/WindowServer",
                12.5,
                536_870_912,
            ),
            row(
                910,
                "chrome",
                "/Applications/Chrome --type=renderer",
                8.2,
                1_073_741_824,
            ),
            row(
                2140,
                "rustc",
                "rustc --edition=2024 main.rs",
                7.9,
                966_367_641,
            ),
            row(666, "spotify", "spotify", 4.6, 721_554_505),
            row(331, "dockerd", "dockerd", 2.4, 268_435_456),
            row(
                1208,
                "code",
                "/Applications/Code Helper (Plugin)",
                1.8,
                536_870_912,
            ),
            row(2401, "sshd", "sshd: mmendes [priv]", 0.3, 8_388_608),
            row(4840, "sleep", "sleep 3000", 0.0, 4096),
        ]
    }

    /// Writes the README stills as SVG, one per beat of the Usage story:
    /// `FRAMES_DIR=docs/img cargo test render_readme_frames -- --ignored --nocapture`
    #[test]
    #[ignore = "writes the README frames instead of asserting on them"]
    fn render_readme_frames() {
        let dir = std::env::var_os("FRAMES_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("target/readme-frames"));
        std::fs::create_dir_all(&dir).expect("frames dir");

        // 1. Just started: the whole table, busiest first, no filter.
        let mut app = app_with(busy(), &[]);
        write_frame_svg(&dir, "ded-main", &mut app);

        // 2. Typed `node server`: the list narrows to the one match, which is
        //    already selected as the top match.
        let mut app = app_with(busy(), &[]);
        for ch in "node server".chars() {
            app.on_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        settle(&mut app);
        write_frame_svg(&dir, "ded-filtered", &mut app);

        // 3. Pressed enter: the confirmation prompt takes over the status line.
        app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        write_frame_svg(&dir, "ded-confirm", &mut app);
    }

    // ── SVG rendering ───────────────────────────────────────────────────────
    //
    // The same TestBackend buffer the assertion tests read, written out as
    // SVG: one background rect per styled cell, then either an exact
    // rectangle for a block glyph (so the CPU meters stay crisp without any
    // font) or a text glyph for everything else. No terminal, no external
    // converter.

    /// Cell size in SVG units: at font-size 20 a monospace advance is 12px.
    const CW: f32 = 12.0;
    const CH: f32 = 24.0;

    /// The theme the frames are drawn with: Reset resolved to concrete colours
    /// (Catppuccin-ish dark), base ratatui colours to their hex.
    fn hex_colour(color: Color) -> &'static str {
        match color {
            Color::Cyan => "#89dceb",
            Color::DarkGray => "#6c7086",
            Color::Red => "#f38ba8",
            Color::Green => "#a6e3a1",
            Color::Yellow => "#f9e2af",
            Color::Black => "#1e1e2e",
            // Gray, White, Reset — and anything the UI picks up later — fall
            // back to the default foreground.
            _ => "#cdd6f4",
        }
    }

    /// One full-cell rectangle, the drawing primitive for meters and selection.
    fn svg_rect(x: f32, y: f32, fraction: f32, fill: &str, opacity: &str) -> String {
        let w = CW * fraction;
        format!(
            "<rect x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{CH}\" fill=\"{fill}\"{opacity}/>\n"
        )
    }

    /// One text glyph, pinned to the cell so font metric drift cannot shift
    /// the columns.
    fn svg_text(
        x: f32,
        y: f32,
        symbol: &str,
        fg: &str,
        bold: bool,
        dim: bool,
        underline: bool,
    ) -> String {
        let ty = y + CH * 0.78;
        let mut extra = String::new();
        if bold {
            extra.push_str(" font-weight=\"700\"");
        }
        if dim {
            extra.push_str(" opacity=\"0.55\"");
        }
        // Underline drawn as a rule, not text-decoration: SVG rasterisers
        // disagree about the attribute, a rect renders everywhere.
        let mut out = format!(
            "<text x=\"{x}\" y=\"{ty}\" fill=\"{fg}\"{extra} textLength=\"{CW}\" \
             lengthAdjust=\"spacingAndGlyphs\">{symbol}</text>\n"
        );
        if underline {
            out.push_str(&format!(
                "<rect x=\"{x}\" y=\"{}\" width=\"{CW}\" height=\"2\" fill=\"{fg}\"/>\n",
                y + CH * 0.92
            ));
        }
        out
    }

    /// Escape the five XML entities; command lines can carry most of them.
    fn xml_escape(symbol: &str) -> String {
        symbol
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&apos;")
    }

    /// Render the UI to an SVG string.
    fn render_svg(app: &mut App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
        terminal.draw(|frame| draw(frame, app)).expect("draw");
        let buffer = terminal.backend().buffer().clone();

        let page_bg = "#1e1e2e";
        let w = f32::from(width) * CW;
        let h = f32::from(height) * CH;
        let mut svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" \
             viewBox=\"0 0 {w} {h}\" font-family=\"'JetBrains Mono','SF Mono',Menlo,DejaVu \
             Sans Mono,Consolas,monospace\" text-rendering=\"geometricPrecision\">\n\
             <rect width=\"{w}\" height=\"{h}\" fill=\"{page_bg}\"/>\n"
        );

        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                let Some(cell) = buffer.cell((x, y)) else {
                    continue;
                };
                // Resolve defaults (page background behind, light text in
                // front), then apply Reversed by swapping — exactly what a
                // terminal would do.
                let mut fg = match cell.fg {
                    Color::Reset => Color::Gray,
                    other => other,
                };
                let mut bg = match cell.bg {
                    Color::Reset => Color::Black, // Black is the page colour
                    other => other,
                };
                if cell.modifier.contains(Modifier::REVERSED) {
                    std::mem::swap(&mut fg, &mut bg);
                }
                let fg_hex = hex_colour(fg);
                let bg_hex = hex_colour(bg);
                let (cx, cy) = (f32::from(x) * CW, f32::from(y) * CH);

                if bg_hex != page_bg {
                    svg.push_str(&svg_rect(cx, cy, 1.0, bg_hex, ""));
                }

                let bold = cell.modifier.contains(Modifier::BOLD);
                let dim = cell.modifier.contains(Modifier::DIM);
                let underline = cell.modifier.contains(Modifier::UNDERLINED);

                // Block glyphs become exact geometry; everything else is text.
                match cell.symbol() {
                    " " => {}
                    "█" => svg.push_str(&svg_rect(cx, cy, 1.0, fg_hex, "")),
                    "░" => svg.push_str(&svg_rect(cx, cy, 1.0, fg_hex, " opacity=\"0.35\"")),
                    "▏" | "▎" | "▍" | "▌" | "▋" | "▊" | "▉" => {
                        let eighths = match cell.symbol() {
                            "▏" => 1.0,
                            "▎" => 2.0,
                            "▍" => 3.0,
                            "▌" => 4.0,
                            "▋" => 5.0,
                            "▊" => 6.0,
                            _ => 7.0,
                        };
                        svg.push_str(&svg_rect(cx, cy, eighths / 8.0, fg_hex, ""));
                    }
                    symbol => {
                        let escaped = xml_escape(symbol);
                        svg.push_str(&svg_text(cx, cy, &escaped, fg_hex, bold, dim, underline));
                    }
                }
            }
        }
        svg.push_str("</svg>\n");
        svg
    }

    /// Write one frame as SVG.
    fn write_frame_svg(dir: &std::path::Path, name: &str, app: &mut App) {
        let svg = render_svg(app, 100, 24);
        let path = dir.join(format!("{name}.svg"));
        std::fs::write(&path, svg).expect("write svg frame");
        println!("wrote {}", path.display());
    }

    /// Writes one SVG per keystroke of the Usage story — `ded`, typing
    /// `node server`, enter — for assembly into the README's demo GIF at
    /// `docs/img/ded-demo.gif`. The whole recipe:
    ///
    ///     GIF_FRAMES_DIR=/tmp/gif cargo test render_gif_frames -- --ignored --nocapture
    ///     (cd /tmp/gif && node ~/dev/ded-cli/dev/render/rasterize.js . /tmp/gif-png frame-*.svg)
    ///     cp /tmp/gif-png/frame-12.png /tmp/gif-png/frame-13.png   # hold the
    ///     cp /tmp/gif-png/frame-12.png /tmp/gif-png/frame-14.png   # last frame
    ///     cp /tmp/gif-png/frame-12.png /tmp/gif-png/frame-15.png   # so it rests
    ///     ffmpeg -framerate 7 -i /tmp/gif-png/frame-%02d.png -filter_complex \
    ///       "[0:v]split[a][b];[a]palettegen[p];[b][p]paletteuse" docs/img/ded-demo.gif
    #[test]
    #[ignore = "writes GIF frames instead of asserting on them"]
    fn render_gif_frames() {
        let dir = std::env::var_os("GIF_FRAMES_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("target/gif-frames"));
        std::fs::create_dir_all(&dir).expect("gif frames dir");

        let mut app = app_with(busy(), &[]);
        write_frame_svg(&dir, "frame-00", &mut app);
        let mut step = 1;
        for ch in "node server".chars() {
            app.on_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
            settle(&mut app);
            write_frame_svg(&dir, &format!("frame-{step:02}"), &mut app);
            step += 1;
        }
        app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        write_frame_svg(&dir, &format!("frame-{step:02}"), &mut app);
    }

    fn row(pid: u32, name: &str, cmdline: &str, cpu: f32, mem: u64) -> ProcRow {
        ProcRow {
            pid: Pid::from_u32(pid),
            name: name.to_string(),
            user: "mmendes".to_string(),
            cpu,
            mem_bytes: mem,
            cmdline: cmdline.to_string(),
        }
    }

    fn app_with(rows: Vec<ProcRow>, extra: &[&str]) -> App {
        let mut argv = vec!["ded"];
        argv.extend_from_slice(extra);
        let args = Args::parse_from(argv);
        let mut app = App::new(&args, Arc::new(AtomicBool::new(false)));
        app.ingest(rows);
        // Let the background matcher finish, so the list is populated.
        for _ in 0..200 {
            app.tick();
            if !app.matcher_running() {
                break;
            }
        }
        app
    }

    fn sample() -> Vec<ProcRow> {
        vec![
            row(
                4821,
                "node",
                "node server.js --port 3000",
                98.3,
                1_288_490_188,
            ),
            row(
                4830,
                "postgres",
                "postgres -D /var/lib/pg",
                34.1,
                858_993_459,
            ),
            row(4840, "sleep", "sleep 3000", 0.0, 4096),
        ]
    }

    /// Prints the layout, for eyeballing a change:
    /// `cargo test preview_the_layout -- --ignored --nocapture`
    #[test]
    #[ignore = "prints the layout instead of asserting on it"]
    fn preview_the_layout() {
        for (width, height) in [(100, 24), (68, 24), (100, 9)] {
            let mut app = app_with(sample(), &[]);
            let mut app = {
                // Give the selection something to sit on other than the first row.
                app.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
                app
            };
            println!(
                "\n=== {width}x{height} ===\n{}",
                render(&mut app, width, height)
            );
        }

        // A list long enough to scroll, to see the scrollbar.
        let many: Vec<ProcRow> = (0..40)
            .map(|n| {
                row(
                    5000 + n,
                    "worker",
                    &format!("worker --shard {n}"),
                    (40 - n) as f32,
                    1024 * 1024 * (n as u64 + 1),
                )
            })
            .collect();
        let mut app = app_with(many, &[]);
        for _ in 0..12 {
            app.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        }
        println!("\n=== scrolling, 100x16 ===\n{}", render(&mut app, 100, 16));
    }

    #[test]
    fn the_sorted_header_carries_a_direction_arrow() {
        let mut app = app_with(sample(), &[]);
        let screen = render(&mut app, 100, 24);
        assert!(
            screen.contains("CPU% ▼"),
            "busiest-first is the default:\n{screen}"
        );

        app.on_header_click(SortColumn::Name);
        let flipped = render(&mut app, 100, 24);
        assert!(flipped.contains("NAME ▲"), "{flipped}");
        assert!(!flipped.contains("CPU% ▼"), "{flipped}");

        app.reset_sort();
        let reset = render(&mut app, 100, 24);
        assert!(reset.contains("CPU% ▼"), "{reset}");
    }

    #[test]
    fn header_clicks_map_to_the_column_under_the_cursor() {
        let app = app_with(sample(), &[]);
        let area = Rect::new(0, 0, 100, 24);
        // The header row is the first row inside the border, y = 1.
        assert_eq!(header_column_at(&app, area, 4, 1), Some(SortColumn::Pid));
        assert_eq!(header_column_at(&app, area, 12, 1), Some(SortColumn::Name));
        assert_eq!(header_column_at(&app, area, 33, 1), Some(SortColumn::User));
        assert_eq!(header_column_at(&app, area, 45, 1), Some(SortColumn::Cpu));
        assert_eq!(header_column_at(&app, area, 55, 1), Some(SortColumn::Mem));
        assert_eq!(header_column_at(&app, area, 90, 1), Some(SortColumn::Cmd));

        // The selection-symbol gutter, other rows, and the border are not columns.
        assert_eq!(header_column_at(&app, area, 1, 1), None);
        assert_eq!(header_column_at(&app, area, 12, 5), None);
        assert_eq!(header_column_at(&app, area, 12, 0), None);

        // On a narrow terminal USER and MEM do not exist, so the same spot
        // lands on a different column and can never sort a hidden one.
        let narrow = Rect::new(0, 0, 50, 24);
        assert_eq!(header_column_at(&app, narrow, 45, 1), Some(SortColumn::Cmd));
    }

    #[test]
    fn body_clicks_map_to_visible_rows_through_the_scroll_offset() {
        let mut app = app_with(sample(), &[]);
        let area = Rect::new(0, 0, 100, 24);
        assert_eq!(body_row_at(&app, area, 30, 2), Some(0));
        assert_eq!(body_row_at(&app, area, 30, 3), Some(1));
        assert_eq!(body_row_at(&app, area, 30, 4), Some(2));
        // Below the last row is nothing, and neither is the header row.
        assert_eq!(body_row_at(&app, area, 30, 5), None);
        assert_eq!(body_row_at(&app, area, 30, 1), None);

        // The mapping goes through the offset the table was last drawn with;
        // an offset is only ever a real position in the visible list.
        app.set_scroll_offset(1);
        assert_eq!(body_row_at(&app, area, 30, 2), Some(1));
        assert_eq!(body_row_at(&app, area, 30, 3), Some(2));
        assert_eq!(body_row_at(&app, area, 30, 4), None); // past the last row
    }

    #[test]
    fn the_panel_border_carries_the_title_and_the_stats() {
        let mut app = app_with(sample(), &[]);
        let screen = render(&mut app, 100, 24);

        assert!(screen.contains("╭"), "rounded corner:\n{screen}");
        assert!(screen.contains("ded"), "title:\n{screen}");
        // Live stats in the border, btop style.
        assert!(screen.contains("3 procs"), "process count:\n{screen}");
        assert!(screen.contains("2.0G"), "total memory:\n{screen}");
        // The bottom-right of the filter line reports the match count.
        assert!(screen.contains("3/3"), "match count:\n{screen}");
    }

    #[test]
    fn the_table_shows_its_columns_and_the_selection_marker() {
        let mut app = app_with(sample(), &[]);
        let screen = render(&mut app, 100, 24);

        for header in ["PID", "NAME", "USER", "CPU%", "MEM", "COMMAND"] {
            assert!(screen.contains(header), "missing {header}:\n{screen}");
        }
        // The busiest process is selected, and marked.
        assert!(screen.contains("▸ 4821"), "selection marker:\n{screen}");
        assert!(screen.contains("node"), "process row:\n{screen}");
    }

    #[test]
    fn the_detail_strip_shows_the_untruncated_command_line() {
        let mut app = app_with(sample(), &[]);
        let screen = render(&mut app, 100, 24);
        assert!(
            screen.contains("node server.js --port 3000"),
            "detail strip:\n{screen}"
        );
        assert!(screen.contains("98.3% cpu"), "detail cpu:\n{screen}");
    }

    #[test]
    fn the_key_hints_appear_when_nothing_else_is_going_on() {
        let mut app = app_with(sample(), &[]);
        let screen = render(&mut app, 100, 24);
        assert!(screen.contains("select"), "hints:\n{screen}");
        assert!(screen.contains("kill"), "hints:\n{screen}");
    }

    #[test]
    fn a_message_replaces_the_key_hints() {
        let mut app = app_with(sample(), &[]);
        app.set_message("sent TERM to 1", Level::Info);
        let screen = render(&mut app, 100, 24);
        assert!(screen.contains("sent TERM to 1"), "message:\n{screen}");
        assert!(
            !screen.contains("select"),
            "hints should be gone:\n{screen}"
        );
    }

    #[test]
    fn the_confirm_prompt_takes_over_the_status_line() {
        let mut app = app_with(sample(), &[]);
        // Enter with no -y asks first, rather than killing.
        app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let screen = render(&mut app, 100, 24);

        assert!(screen.contains("[y/N]"), "prompt:\n{screen}");
        assert!(screen.contains("kill"), "prompt label:\n{screen}");
        assert!(screen.contains("4821"), "the pid being killed:\n{screen}");
        assert!(
            !screen.contains("select"),
            "hints should be gone:\n{screen}"
        );
    }

    #[test]
    fn optional_columns_are_dropped_on_a_narrow_terminal() {
        let mut app = app_with(sample(), &[]);
        let wide = render(&mut app, 100, 24);
        assert!(wide.contains("USER") && wide.contains("MEM"), "{wide}");

        let mut app = app_with(sample(), &[]);
        let narrow = render(&mut app, 64, 24);
        assert!(!narrow.contains("USER"), "USER should go first:\n{narrow}");
        assert!(narrow.contains("MEM"), "MEM should survive:\n{narrow}");

        let mut app = app_with(sample(), &[]);
        let tiny = render(&mut app, 50, 24);
        assert!(!tiny.contains("USER") && !tiny.contains("MEM"), "{tiny}");
        // The command line is the last thing to go.
        assert!(tiny.contains("COMMAND"), "{tiny}");
    }

    #[test]
    fn the_frame_is_dropped_on_a_short_terminal() {
        let mut app = app_with(sample(), &[]);
        let tall = render(&mut app, 100, 24);
        assert!(tall.contains("╭"), "{tall}");

        // Short: no border, no detail strip, but the list and prompt remain.
        let mut app = app_with(sample(), &[]);
        let short = render(&mut app, 100, 8);
        assert!(!short.contains("╭"), "border should go:\n{short}");
        assert!(short.contains("❯"), "prompt should stay:\n{short}");
        assert!(short.contains("4821"), "rows should stay:\n{short}");
    }

    #[test]
    fn an_empty_filter_says_what_it_is_for() {
        let mut app = app_with(sample(), &[]);
        let screen = render(&mut app, 100, 24);
        assert!(screen.contains("type to filter"), "{screen}");

        // It goes away as soon as there is a query to show instead.
        app.on_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        let typed = render(&mut app, 100, 24);
        assert!(!typed.contains("type to filter"), "{typed}");
    }

    #[test]
    fn a_long_list_gets_a_scrollbar_and_a_short_one_does_not() {
        // Three rows fit, so there is nothing to scroll and no cell is spent.
        let mut app = app_with(sample(), &[]);
        let short = render(&mut app, 100, 24);
        assert!(
            !short.contains('║'),
            "short list should have no track:\n{short}"
        );

        // Forty rows do not fit in 24 lines. `║` is the track, which only the
        // scrollbar draws — `█` would be ambiguous, the CPU meters use it too.
        let many: Vec<ProcRow> = (0..40)
            .map(|n| row(5000 + n, "worker", "worker --shard", 1.0, 1024))
            .collect();
        let mut app = app_with(many, &[]);
        let long = render(&mut app, 100, 24);
        assert!(
            long.contains('║'),
            "long list should have a scrollbar:\n{long}"
        );
    }

    #[test]
    fn the_meter_is_always_exactly_the_requested_width() {
        for value in [0.0, 0.1, 2.0, 12.5, 50.0, 99.9, 100.0, 400.0] {
            let (filled, track) = meter(value, METER_WIDTH);
            assert_eq!(
                filled.chars().count() + track.chars().count(),
                METER_WIDTH,
                "meter({value}) was the wrong width"
            );
        }
    }

    #[test]
    fn the_meter_fills_in_proportion_to_load() {
        assert_eq!(meter(0.0, 6), (String::new(), "░░░░░░".to_string()));
        assert_eq!(meter(50.0, 6), ("███".to_string(), "░░░".to_string()));
        assert_eq!(meter(100.0, 6), ("██████".to_string(), String::new()));
        // Capped, because CPU can exceed 100% on a multi-core machine.
        assert_eq!(meter(400.0, 6), ("██████".to_string(), String::new()));
        // A partial block shows the remainder rather than rounding it away.
        assert_eq!(meter(4.0, 6), ("▎".to_string(), "░░░░░".to_string()));
    }

    #[test]
    fn the_meter_colour_climbs_with_load() {
        assert_eq!(load_colour(0.0), Color::Green);
        assert_eq!(load_colour(24.9), Color::Green);
        assert_eq!(load_colour(25.0), Color::Yellow);
        assert_eq!(load_colour(59.9), Color::Yellow);
        assert_eq!(load_colour(60.0), Color::Red);
        assert_eq!(load_colour(300.0), Color::Red);
    }

    #[test]
    fn memory_is_rendered_in_readable_units() {
        assert_eq!(human_bytes(0), "0B");
        assert_eq!(human_bytes(512), "512B");
        assert_eq!(human_bytes(2048), "2.0K");
        assert_eq!(human_bytes(1024 * 1024 * 3 / 2), "1.5M");
        assert_eq!(human_bytes(1024 * 1024 * 1024), "1.0G");
    }
}
