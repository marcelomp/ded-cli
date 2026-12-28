//! Terminal setup and the event loop.

use std::io;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, Event};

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
    let result = event_loop(terminal, &mut killer, &refresher, args);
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

    while !app.should_quit() {
        // 1. Input. Poll with a timeout, then drain whatever else is queued so
        //    a burst of keystrokes is handled in one pass.
        if event::poll(Duration::from_millis(POLL_MS))? {
            handle_events(&mut app)?;
            while event::poll(Duration::ZERO)? {
                handle_events(&mut app)?;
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
            terminal.draw(|frame| ui::draw(frame, &mut app))?;
            dirty = false;
        }
    }

    Ok(app.take_farewell())
}

fn handle_events(app: &mut App) -> io::Result<()> {
    if let Event::Key(key) = event::read()? {
        app.on_key(key);
    }
    Ok(())
}
