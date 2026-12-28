//! Reading processes, and the background thread that keeps a fresh list ready.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use sysinfo::{Pid, Process, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind, Users};

/// One process, flattened into everything the list and the matcher need.
#[derive(Clone, Debug, PartialEq)]
pub struct ProcRow {
    pub pid: Pid,
    pub name: String,
    pub user: String,
    pub cpu: f32,
    pub mem_bytes: u64,
    pub cmdline: String,
}

impl ProcRow {
    /// The text the fuzzy matcher searches: name and command line in one
    /// haystack, so `ss node` finds the node process running `ss`.
    pub fn haystack(&self) -> String {
        if self.cmdline.is_empty() {
            self.name.clone()
        } else {
            format!("{} {}", self.name, self.cmdline)
        }
    }

    /// A short human label for status messages.
    pub fn label(&self) -> String {
        format!("{} {}", self.pid, self.name)
    }
}

pub trait ProcSource {
    fn snapshot(&mut self) -> Vec<ProcRow>;
}

/// Reads processes with `sysinfo`, resolving uids to usernames once.
pub struct SysinfoSource {
    system: System,
    users: Option<Users>,
}

impl SysinfoSource {
    pub fn new() -> Result<Self, sysinfo::Error> {
        // `System::new()` is fallible in sysinfo 0.40, as is `Users`.
        let system = System::new()?;
        // Failing to read the user list is survivable: names fall back to `?`.
        let users = Users::new_with_refreshed_list().ok();
        Ok(Self { system, users })
    }
}

/// Everything the list shows, and nothing we do not need.
///
/// `without_tasks` matters on Linux, where threads are reported as processes in
/// their own right and would otherwise flood the list.
fn process_kind() -> ProcessRefreshKind {
    ProcessRefreshKind::nothing()
        .with_cpu()
        .with_memory()
        .with_cmd(UpdateKind::OnlyIfNotSet)
        .with_user(UpdateKind::OnlyIfNotSet)
        .without_tasks()
}

impl ProcSource for SysinfoSource {
    fn snapshot(&mut self) -> Vec<ProcRow> {
        self.system
            .refresh_processes_specifics(ProcessesToUpdate::All, true, process_kind());

        let users = self.users.as_ref();
        self.system
            .processes()
            .values()
            .map(|process| row_of(process, users))
            .collect()
    }
}

fn row_of(process: &Process, users: Option<&Users>) -> ProcRow {
    let name = process.name().to_string_lossy().into_owned();
    let cmdline = process
        .cmd()
        .iter()
        .map(|arg| arg.to_string_lossy())
        .collect::<Vec<_>>()
        .join(" ");
    let user = users
        .and_then(|users| process.user_id().and_then(|uid| users.get_user_by_id(uid)))
        .map(|user| user.name().to_string())
        .unwrap_or_else(|| "?".to_string());

    ProcRow {
        pid: process.pid(),
        name,
        user,
        cpu: process.cpu_usage(),
        mem_bytes: process.memory(),
        cmdline,
    }
}

/// How long to wait between the two refreshes that make CPU% meaningful.
const CPU_BASELINE: Duration = Duration::from_millis(250);

/// A message from the UI to the polling thread.
enum Poke {
    /// Poll once, immediately — even while periodic polling is paused.
    Refresh,
    /// Suspend or resume periodic polling.
    SetPaused(bool),
}

/// Owns the background thread that polls for processes.
///
/// The UI never blocks on `sysinfo`: it asks for the newest snapshot, and the
/// thread keeps only the most recent one waiting.
pub struct Refresher {
    rx: Receiver<Vec<ProcRow>>,
    nudge: Sender<Poke>,
    _handle: JoinHandle<()>,
}

impl Refresher {
    pub fn spawn<S: ProcSource + Send + 'static>(mut source: S, interval: Duration) -> Self {
        let (tx, rx) = mpsc::channel();
        let (nudge, nudge_rx) = mpsc::channel();

        let handle = thread::spawn(move || {
            // The first refresh has no previous sample to compare against, so
            // every process would report 0.0% CPU. Take one reading, wait, then
            // take the one that actually gets shown.
            source.snapshot();
            thread::sleep(CPU_BASELINE);

            // Each pass of the outer loop sends one snapshot; the inner loop
            // waits for a reason to send the next one. While paused there is
            // no periodic reason: the list is frozen, so the UI withholds
            // snapshots anyway, and scanning the whole process table for data
            // nobody will show is pure waste. A `Refresh` pokes through — it
            // buys exactly one fresh snapshot — and unpausing resumes the
            // regular cadence. Every exit from the inner loop is a decision
            // to send.
            let mut paused = false;
            loop {
                if tx.send(source.snapshot()).is_err() {
                    return; // the UI is gone
                }
                loop {
                    if paused {
                        match nudge_rx.recv() {
                            Ok(Poke::Refresh) => {
                                while nudge_rx.try_recv().is_ok() {}
                                break;
                            }
                            Ok(Poke::SetPaused(false)) => {
                                paused = false;
                                break;
                            }
                            Ok(Poke::SetPaused(true)) => {}
                            Err(_) => return,
                        }
                    } else {
                        match nudge_rx.recv_timeout(interval) {
                            Ok(Poke::Refresh) => {
                                // Collapse a burst of nudges into one extra poll.
                                while nudge_rx.try_recv().is_ok() {}
                                break;
                            }
                            Ok(Poke::SetPaused(true)) => paused = true,
                            Ok(Poke::SetPaused(false)) => {}
                            Err(RecvTimeoutError::Timeout) => break,
                            Err(RecvTimeoutError::Disconnected) => return,
                        }
                    }
                }
            }
        });

        Self {
            rx,
            nudge,
            // Held only to keep the thread owned. Dropping this `Refresher`
            // drops the channels too, so the thread's next send or wait fails
            // and it returns on its own; we never join, which would block for up
            // to one interval.
            _handle: handle,
        }
    }

    /// The newest snapshot, discarding any that were overtaken.
    pub fn latest(&self) -> Option<Vec<ProcRow>> {
        let mut newest = None;
        while let Ok(rows) = self.rx.try_recv() {
            newest = Some(rows);
        }
        newest
    }

    /// Ask the thread to poll again without waiting out the interval.
    pub fn refresh_now(&self) {
        let _ = self.nudge.send(Poke::Refresh);
    }

    /// Suspend or resume periodic polling. While suspended a `refresh_now`
    /// still produces exactly one fresh snapshot; a resume starts sweeping
    /// again immediately.
    pub fn set_paused(&self, paused: bool) {
        let _ = self.nudge.send(Poke::SetPaused(paused));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn row(name: &str, cmdline: &str) -> ProcRow {
        ProcRow {
            pid: Pid::from_u32(1),
            name: name.to_string(),
            user: "mmendes".to_string(),
            cpu: 0.0,
            mem_bytes: 0,
            cmdline: cmdline.to_string(),
        }
    }

    #[test]
    fn haystack_combines_name_and_command_line() {
        assert_eq!(
            row("node", "node server.js").haystack(),
            "node node server.js"
        );
    }

    #[test]
    fn haystack_is_just_the_name_without_a_command_line() {
        assert_eq!(row("kworker", "").haystack(), "kworker");
    }

    /// A source that counts its sweeps in the one field a test can read back:
    /// the row's cpu value is the sweep number.
    struct SweepCounter {
        n: u32,
    }

    impl ProcSource for SweepCounter {
        fn snapshot(&mut self) -> Vec<ProcRow> {
            self.n += 1;
            let mut first = row("counter", "");
            first.cpu = self.n as f32;
            vec![first]
        }
    }

    /// Poll until `check` holds or a generous deadline passes, so a loaded CI
    /// machine does not flake on thread scheduling.
    fn wait_for(mut check: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if check() {
                return true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        check()
    }

    fn sweep_of(refresher: &Refresher) -> Option<u32> {
        refresher.latest().map(|rows| rows[0].cpu as u32)
    }

    #[test]
    fn pause_stops_the_sweeps_and_a_refresh_poke_still_gets_through() {
        let refresher = Refresher::spawn(SweepCounter { n: 0 }, Duration::from_millis(10));

        // The startup pair (baseline + first real snapshot) has landed.
        assert!(wait_for(|| sweep_of(&refresher).is_some()));

        refresher.set_paused(true);
        // Give the thread time to take the pause, then demand five full
        // intervals of silence to be sure the periodic sweep has stopped.
        let quiesced = wait_for(|| {
            thread::sleep(Duration::from_millis(50));
            refresher.latest().is_none()
        });
        assert!(quiesced, "sweeps continued after pause");
        let paused_sweep = sweep_of(&refresher);

        // A refresh request buys exactly one fresh snapshot despite the pause.
        refresher.refresh_now();
        assert!(wait_for(|| {
            matches!(sweep_of(&refresher), Some(n) if Some(n) != paused_sweep)
        }));

        // And unpausing resumes the regular cadence.
        refresher.set_paused(false);
        let resumed = sweep_of(&refresher);
        assert!(wait_for(|| {
            matches!(sweep_of(&refresher), Some(n) if Some(n) != resumed)
        }));
    }
}
