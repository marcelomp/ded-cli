//! Terminal setup and the event loop.

use std::io;
use std::io::stdout;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::layout::Rect;

use crate::app::{App, Level};
use crate::cli::Args;
use crate::kill::{Killer, Sig, SysinfoKiller, dispatch, targets_contain_us};
use crate::proc::{Refresher, SysinfoSource};
use crate::ui;

/// How long to wait for a key before looking at everything else.
const POLL_MS: u64 = 50;

/// Runs the interface. On success returns a line to print once the terminal has
/// been handed back, which one-shot runs use to report what they killed.
pub fn run(args: &Args) -> Result<Option<String>, Box<dyn std::error::Error>> {
    // Build the process source before entering the alternate screen, so a
    // failure here is reported as an ordinary error on a normal terminal.
    let source = SysinfoSource::new()?;
    let refresher = Refresher::spawn(source, args.interval());
    let mut killer = SysinfoKiller::new()?;

    // `ratatui::init` installs a panic hook that restores the terminal, so a
    // panic anywhere below cannot leave the shell in raw mode.
    let terminal = ratatui::init();
    // Capturing the mouse is what makes header clicks possible at all. It
    // also means the terminal hands ded every click and wheel tick instead of
    // scrolling the scrollback — which is why the wheel moves the selection.
    // Release it on every exit path, including errors, before the terminal
    // itself is restored.
    let _ = execute!(stdout(), EnableMouseCapture);
    let result = event_loop(terminal, &mut killer, &refresher, args);
    let _ = execute!(stdout(), DisableMouseCapture);
    ratatui::restore();
    result
}

fn event_loop(
    mut terminal: DefaultTerminal,
    killer: &mut SysinfoKiller,
    refresher: &Refresher,
    args: &Args,
) -> Result<Option<String>, Box<dyn std::error::Error>> {
    let mut app = App::new(args, Arc::new(AtomicBool::new(false)));
    let mut dirty = true;
    let mut sweeps_paused = app.is_frozen();
    // Where the last frame was drawn, so mouse clicks can be mapped to what
    // they visually landed on. Written by the draw call itself.
    let mut frame_area = Rect::ZERO;

    while !app.should_quit() {
        // 1. Input. Poll with a timeout, then drain whatever else is queued so
        //    a burst of keystrokes is handled in one pass.
        if event::poll(Duration::from_millis(POLL_MS))? {
            handle_events(&mut app, frame_area, event::read()?)?;
            while event::poll(Duration::ZERO)? {
                handle_events(&mut app, frame_area, event::read()?)?;
            }
            dirty = true;
        }

        // 2. Fresh process data.
        if app.take_force_refresh() {
            refresher.refresh_now();
        }
        if let Some(rows) = refresher.latest() {
            app.ingest(rows);
            dirty = true;
        }

        // 3. A kill the user asked for.
        if let Some(row) = app.take_kill_request() {
            let targets = killer.resolve(row.pid, app.scope());
            if targets.is_empty() {
                app.set_message(
                    format!("could not determine what to signal for {}", row.label()),
                    Level::Error,
                );
            } else if targets_contain_us(&targets) {
                // A --children kill of one of ded's ancestors — the shell that
                // launched it, say — resolves to a tree that includes ded.
                app.set_message(
                    "refusing: that process tree contains ded itself",
                    Level::Error,
                );
            } else {
                let result = dispatch(killer, &targets, app.first_signal());
                app.record_dispatch(&row, targets, &result);
            }
            dirty = true;
        }

        // 4. Escalate a kill that has not taken effect.
        if let Some(pending) = app.pending_snapshot() {
            let alive = killer.is_alive(pending.primary);
            if pending.should_escalate(alive, app.escalate_after()) {
                let result = dispatch(killer, &pending.targets, Sig::Kill);
                app.mark_escalated(&result);
                dirty = true;
            } else if !alive {
                app.mark_exited();
                dirty = true;
            }
        }

        // 5. Let the matcher work, then draw only if something changed.
        if app.tick() {
            dirty = true;
        }

        // 6. While a filter holds the list frozen the UI withholds snapshots,
        //    so stop paying for them: pause the scanner entirely, and let it
        //    resume the moment the list is live again.
        if app.is_frozen() != sweeps_paused {
            sweeps_paused = app.is_frozen();
            refresher.set_paused(sweeps_paused);
        }

        if dirty {
            terminal.draw(|frame| {
                frame_area = frame.area();
                ui::draw(frame, &mut app);
            })?;
            dirty = false;
        }
    }

    Ok(app.take_farewell())
}

fn handle_events(app: &mut App, area: Rect, event: Event) -> io::Result<()> {
    match event {
        Event::Key(key) => app.on_key(key),
        Event::Mouse(mouse) => handle_mouse(app, area, mouse),
        _ => {}
    }
    Ok(())
}

/// Mouse input. With capture on, the terminal gives ded every click and wheel
/// tick: headers sort, rows select, the wheel moves the selection. Anything
/// else — drags, releases, motion — is ignored.
fn handle_mouse(app: &mut App, area: Rect, mouse: MouseEvent) {
    match mouse.kind {
        MouseEventKind::Down(MouseButton::Left) => {
            if let Some(column) = ui::header_column_at(app, area, mouse.column, mouse.row) {
                app.on_header_click(column);
            } else if let Some(index) = ui::body_row_at(app, area, mouse.column, mouse.row) {
                app.select_visible(index);
            }
        }
        MouseEventKind::ScrollUp => app.move_selection(-1),
        MouseEventKind::ScrollDown => app.move_selection(1),
        _ => {}
    }
}
