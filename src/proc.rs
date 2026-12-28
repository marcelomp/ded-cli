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

/// Owns the background thread that polls for processes.
///
/// The UI never blocks on `sysinfo`: it asks for the newest snapshot, and the
/// thread keeps only the most recent one waiting.
pub struct Refresher {
    rx: Receiver<Vec<ProcRow>>,
    nudge: Sender<()>,
    _handle: JoinHandle<()>,
}

impl Refresher {
    pub fn spawn(mut source: SysinfoSource, interval: Duration) -> Self {
        let (tx, rx) = mpsc::channel();
        let (nudge, nudge_rx) = mpsc::channel();

        let handle = thread::spawn(move || {
            // The first refresh has no previous sample to compare against, so
            // every process would report 0.0% CPU. Take one reading, wait, then
            // take the one that actually gets shown.
            source.snapshot();
            thread::sleep(CPU_BASELINE);

            loop {
                if tx.send(source.snapshot()).is_err() {
                    return; // the UI is gone
                }
                match nudge_rx.recv_timeout(interval) {
                    Ok(()) => {
                        // Collapse a burst of nudges into one extra poll.
                        while nudge_rx.try_recv().is_ok() {}
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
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
        let _ = self.nudge.send(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
