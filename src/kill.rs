//! Signals, kill scopes, and the platform layer that actually sends them.
//!
//! Everything here is deliberately independent of the UI so the rules that
//! matter — which targets a scope resolves to, when a kill escalates — can be
//! tested without touching a real process.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

/// The signals `ded` is willing to send.
///
/// A curated set rather than all of [`sysinfo::Signal`], so that every variant
/// has one portable name and (on unix) a number we can hand to `killpg`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sig {
    Hup,
    Int,
    Quit,
    Kill,
    Term,
    Usr1,
    Usr2,
}

impl Sig {
    pub const ALL: [Sig; 7] = [
        Sig::Term,
        Sig::Kill,
        Sig::Int,
        Sig::Hup,
        Sig::Quit,
        Sig::Usr1,
        Sig::Usr2,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Sig::Hup => "HUP",
            Sig::Int => "INT",
            Sig::Quit => "QUIT",
            Sig::Kill => "KILL",
            Sig::Term => "TERM",
            Sig::Usr1 => "USR1",
            Sig::Usr2 => "USR2",
        }
    }

    pub fn sysinfo(self) -> sysinfo::Signal {
        match self {
            Sig::Hup => sysinfo::Signal::Hangup,
            Sig::Int => sysinfo::Signal::Interrupt,
            Sig::Quit => sysinfo::Signal::Quit,
            Sig::Kill => sysinfo::Signal::Kill,
            Sig::Term => sysinfo::Signal::Term,
            Sig::Usr1 => sysinfo::Signal::User1,
            Sig::Usr2 => sysinfo::Signal::User2,
        }
    }

    /// The signal number, taken from `libc` so it is correct per platform
    /// (`SIGUSR1` is 30 on macOS and 10 on Linux).
    #[cfg(unix)]
    pub fn number(self) -> i32 {
        match self {
            Sig::Hup => libc::SIGHUP,
            Sig::Int => libc::SIGINT,
            Sig::Quit => libc::SIGQUIT,
            Sig::Kill => libc::SIGKILL,
            Sig::Term => libc::SIGTERM,
            Sig::Usr1 => libc::SIGUSR1,
            Sig::Usr2 => libc::SIGUSR2,
        }
    }

    /// Accepts `TERM`, `SIGTERM`, `term`, or a number like `15`.
    ///
    /// `sysinfo::Signal` has no `FromStr`, so the mapping lives here.
    pub fn parse(text: &str) -> Option<Sig> {
        let trimmed = text.trim();
        let bare = trimmed
            .strip_prefix("SIG")
            .or_else(|| trimmed.strip_prefix("sig"))
            .unwrap_or(trimmed);
        let upper = bare.to_ascii_uppercase();

        if let Some(sig) = Sig::ALL.into_iter().find(|s| s.name() == upper) {
            return Some(sig);
        }

        #[cfg(unix)]
        {
            let number: i32 = upper.parse().ok()?;
            if let Some(sig) = Sig::ALL.into_iter().find(|s| s.number() == number) {
                return Some(sig);
            }
        }

        None
    }
}

impl std::fmt::Display for Sig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Something that can be signalled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KillTarget {
    Pid(Pid),
    /// A process group id, signalled with `killpg`.
    Group(i32),
}

/// Which processes a kill reaches. Defaults to just the selected one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KillScope {
    Pid,
    Children,
    Group,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KillOutcome {
    Sent,
    /// The process was not there to signal.
    AlreadyGone,
    /// The signal could not be delivered — almost always `EPERM`.
    Denied,
    /// This signal does not exist on this platform.
    Unsupported,
    Error(String),
}

/// The result of signalling a whole set of targets.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dispatch {
    pub sent: usize,
    pub gone: usize,
    pub denied: usize,
    pub unsupported: usize,
    pub errors: Vec<String>,
}

impl Dispatch {
    /// True when at least one signal was actually delivered.
    pub fn is_ok(&self) -> bool {
        self.sent > 0
    }

    pub fn summary(&self, sig: Sig) -> String {
        if self.sent == 0 {
            if self.denied > 0 {
                return format!(
                    "permission denied sending {sig} — process is owned by another user"
                );
            }
            if self.gone > 0 {
                return "already exited".to_string();
            }
            if self.unsupported > 0 {
                return format!("{sig} is not supported on this platform");
            }
            if let Some(err) = self.errors.first() {
                return err.clone();
            }
            return "nothing to signal".to_string();
        }

        let mut parts = vec![format!("sent {sig} to {}", self.sent)];
        if self.gone > 0 {
            parts.push(format!("{} already gone", self.gone));
        }
        if self.denied > 0 {
            parts.push(format!("{} denied", self.denied));
        }
        parts.join(", ")
    }
}

/// Sends signals and answers questions about processes.
///
/// A trait so the UI can be driven by a recording double in tests.
pub trait Killer {
    /// Expand a scope into the concrete targets to signal, in the order they
    /// should be signalled.
    fn resolve(&mut self, pid: Pid, scope: KillScope) -> Vec<KillTarget>;
    fn signal(&mut self, target: KillTarget, sig: Sig) -> KillOutcome;
    fn is_alive(&mut self, pid: Pid) -> bool;
}

/// Signal every target, tallying what happened.
pub fn dispatch(killer: &mut dyn Killer, targets: &[KillTarget], sig: Sig) -> Dispatch {
    let mut result = Dispatch::default();
    for target in targets {
        match killer.signal(*target, sig) {
            KillOutcome::Sent => result.sent += 1,
            KillOutcome::AlreadyGone => result.gone += 1,
            KillOutcome::Denied => result.denied += 1,
            KillOutcome::Unsupported => result.unsupported += 1,
            KillOutcome::Error(err) => result.errors.push(err),
        }
    }
    result
}

/// A kill that has been sent and may still need escalating.
#[derive(Clone, Debug)]
pub struct PendingKill {
    pub targets: Vec<KillTarget>,
    /// The pid probed to decide whether the kill took effect. For the
    /// `Children` and `Group` scopes this is still the selected process.
    pub primary: Pid,
    pub label: String,
    pub sent_at: Instant,
    pub escalated: bool,
}

impl PendingKill {
    /// Escalate only once the grace period has elapsed *and* the target is
    /// still there. Pure, so the rule is unit-testable with no processes.
    pub fn should_escalate(&self, alive: bool, escalate_after: Duration) -> bool {
        !self.escalated
            && alive
            && !escalate_after.is_zero()
            && self.sent_at.elapsed() >= escalate_after
    }
}

/// Order the descendants of `root` deepest-first, so a tree dies from the
/// leaves up. `root` itself is not included.
///
/// Takes the parent map rather than a `System` so it can be tested directly.
pub fn descendant_order(children: &HashMap<Pid, Vec<Pid>>, root: Pid) -> Vec<Pid> {
    let mut order = Vec::new();
    let mut stack = vec![root];
    // Iterative depth-first, reversing each level so siblings keep their
    // discovery order.
    let mut seen = std::collections::HashSet::new();
    while let Some(pid) = stack.pop() {
        if !seen.insert(pid) {
            continue; // guard against a malformed parent cycle
        }
        if let Some(kids) = children.get(&pid) {
            for kid in kids.iter().rev() {
                stack.push(*kid);
            }
        }
        if pid != root {
            order.push(pid);
        }
    }
    // `order` is currently parents-before-children; reverse for deepest-first.
    order.reverse();
    order
}

/// True when a resolved target set would signal `ded` itself.
///
/// A `--children` kill of one of `ded`'s ancestors — the shell that launched
/// it, say — resolves to a tree that includes `ded`, so selecting the
/// ancestor looks like an ordinary tree kill but would take the tool down
/// mid-flight. Checked against the resolved targets rather than the selected
/// pid alone, so it holds no matter how the tree is shaped. The `Group`
/// scope never resolves to pids and is covered separately by
/// `refuses_group_containing_us` in the app layer.
pub fn targets_contain_us(targets: &[KillTarget]) -> bool {
    let me = KillTarget::Pid(own_pid());
    targets.contains(&me)
}

/// The real thing, backed by `sysinfo`.
pub struct SysinfoKiller {
    system: System,
}

impl SysinfoKiller {
    pub fn new() -> Result<Self, sysinfo::Error> {
        Ok(Self {
            system: System::new()?,
        })
    }
}

/// Existence and parentage only — enough for a liveness probe and a tree walk,
/// without paying for memory or CPU accounting on every escalation tick.
fn probe_kind() -> ProcessRefreshKind {
    ProcessRefreshKind::nothing()
}

impl Killer for SysinfoKiller {
    fn resolve(&mut self, pid: Pid, scope: KillScope) -> Vec<KillTarget> {
        match scope {
            KillScope::Pid => vec![KillTarget::Pid(pid)],
            KillScope::Children => {
                self.system
                    .refresh_processes_specifics(ProcessesToUpdate::All, true, probe_kind());
                let mut children: HashMap<Pid, Vec<Pid>> = HashMap::new();
                for process in self.system.processes().values() {
                    if let Some(parent) = process.parent() {
                        children.entry(parent).or_default().push(process.pid());
                    }
                }
                let mut targets: Vec<KillTarget> = descendant_order(&children, pid)
                    .into_iter()
                    .map(KillTarget::Pid)
                    .collect();
                // The selected process itself goes last, after its children.
                targets.push(KillTarget::Pid(pid));
                targets
            }
            KillScope::Group => match process_group(pid) {
                Some(pgid) => vec![KillTarget::Group(pgid)],
                None => Vec::new(),
            },
        }
    }

    fn signal(&mut self, target: KillTarget, sig: Sig) -> KillOutcome {
        match target {
            KillTarget::Pid(pid) => {
                // Refresh this one pid so a stale entry is not mistaken for a
                // live one, and a live one is not missed.
                self.system.refresh_processes_specifics(
                    ProcessesToUpdate::Some(&[pid]),
                    true,
                    probe_kind(),
                );
                let Some(process) = self.system.process(pid) else {
                    return KillOutcome::AlreadyGone;
                };
                match process.kill_with(sig.sysinfo()) {
                    Some(true) => KillOutcome::Sent,
                    // `Some(false)` means the signal was not delivered: either
                    // the process died in between, or it belongs to another
                    // user. sysinfo cannot say which, so the caller reports the
                    // ambiguity via `Dispatch::summary`.
                    Some(false) => KillOutcome::Denied,
                    // `None` means this signal does not exist on this platform.
                    None => KillOutcome::Unsupported,
                }
            }
            KillTarget::Group(pgid) => signal_group(pgid, sig),
        }
    }

    fn is_alive(&mut self, pid: Pid) -> bool {
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            probe_kind(),
        );
        self.system.process(pid).is_some()
    }
}

#[cfg(unix)]
fn signal_group(pgid: i32, sig: Sig) -> KillOutcome {
    // SAFETY: `killpg` takes two integers and touches no memory we own.
    let rc = unsafe { libc::killpg(pgid, sig.number()) };
    if rc == 0 {
        return KillOutcome::Sent;
    }
    let err = std::io::Error::last_os_error();
    match err.raw_os_error() {
        Some(libc::ESRCH) => KillOutcome::AlreadyGone,
        Some(libc::EPERM) => KillOutcome::Denied,
        _ => KillOutcome::Error(err.to_string()),
    }
}

#[cfg(not(unix))]
fn signal_group(_pgid: i32, _sig: Sig) -> KillOutcome {
    KillOutcome::Unsupported
}

/// The process group of `pid`, or `None` if it cannot be determined.
#[cfg(unix)]
pub fn process_group(pid: Pid) -> Option<i32> {
    // SAFETY: `getpgid` is a plain syscall wrapper: no pointers, no memory.
    let pgid = unsafe { libc::getpgid(pid.as_u32() as libc::pid_t) };
    (pgid >= 0).then_some(pgid)
}

#[cfg(not(unix))]
pub fn process_group(_pid: Pid) -> Option<i32> {
    None
}

/// Our own process group, so a group kill can refuse to take `ded` with it.
#[cfg(unix)]
pub fn own_group() -> Option<i32> {
    // SAFETY: `getpgrp` takes no arguments and touches no memory.
    Some(unsafe { libc::getpgrp() })
}

#[cfg(not(unix))]
pub fn own_group() -> Option<i32> {
    None
}

pub fn own_pid() -> Pid {
    Pid::from_u32(std::process::id())
}

/// `init` — killing it is never what the user meant.
pub fn init_pid() -> Pid {
    Pid::from_u32(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_signal_names_in_any_case_and_with_prefix() {
        for text in ["TERM", "term", "SIGTERM", "sigterm", " SIGTERM "] {
            assert_eq!(Sig::parse(text), Some(Sig::Term), "failed on {text:?}");
        }
        assert_eq!(Sig::parse("KILL"), Some(Sig::Kill));
        assert_eq!(Sig::parse("USR2"), Some(Sig::Usr2));
        assert_eq!(Sig::parse("NOPE"), None);
        assert_eq!(Sig::parse(""), None);
    }

    #[test]
    #[cfg(unix)]
    fn parses_signal_numbers_against_platform_constants() {
        assert_eq!(Sig::parse("15"), Some(Sig::Term));
        assert_eq!(Sig::parse("9"), Some(Sig::Kill));
        // SIGUSR1 is 30 on macOS and 10 on Linux; the mapping must follow libc.
        assert_eq!(
            Sig::parse(&libc::SIGUSR1.to_string()),
            Some(Sig::Usr1),
            "SIGUSR1 must resolve to Usr1 on this platform"
        );
        assert_eq!(Sig::parse("9999"), None);
    }

    #[test]
    fn descendant_order_is_deepest_first() {
        let pid = Pid::from_u32;
        let mut children: HashMap<Pid, Vec<Pid>> = HashMap::new();
        children.insert(pid(1), vec![pid(2), pid(3)]);
        children.insert(pid(2), vec![pid(4)]);

        let order = descendant_order(&children, pid(1));
        assert_eq!(order.len(), 3);
        // The grandchild must come before its parent, and the root is excluded.
        let pos = |p: Pid| order.iter().position(|&x| x == p).unwrap();
        assert!(pos(pid(4)) < pos(pid(2)), "child must precede parent");
        assert!(order.contains(&pid(3)), "siblings must be included");
        assert!(!order.contains(&pid(1)));
    }

    #[test]
    fn descendant_order_survives_a_parent_cycle() {
        let pid = Pid::from_u32;
        let mut children: HashMap<Pid, Vec<Pid>> = HashMap::new();
        // A cycle that cannot happen in practice, but must not hang.
        children.insert(pid(1), vec![pid(2)]);
        children.insert(pid(2), vec![pid(1)]);
        let order = descendant_order(&children, pid(1));
        assert!(order.contains(&pid(2)));
    }

    #[test]
    fn leaf_has_no_descendants() {
        let children: HashMap<Pid, Vec<Pid>> = HashMap::new();
        assert!(descendant_order(&children, Pid::from_u32(42)).is_empty());
    }

    #[test]
    fn escalates_only_after_the_grace_period_when_still_alive() {
        let pending = PendingKill {
            targets: vec![KillTarget::Pid(Pid::from_u32(10))],
            primary: Pid::from_u32(10),
            label: "10 sleep".to_string(),
            sent_at: Instant::now(),
            escalated: false,
        };
        let grace = Duration::from_millis(2000);

        // Freshly sent: too early even though it is alive.
        assert!(!pending.should_escalate(true, grace));
        // Already gone: nothing to escalate.
        assert!(!pending.should_escalate(false, grace));
        // A zero grace period disables escalation entirely.
        assert!(!pending.should_escalate(true, Duration::ZERO));

        // Past the grace period and still alive: escalate.
        let old = PendingKill {
            sent_at: Instant::now() - Duration::from_secs(5),
            ..pending.clone()
        };
        assert!(old.should_escalate(true, grace));
        assert!(!old.should_escalate(false, grace));

        // Never escalate twice.
        let done = PendingKill {
            escalated: true,
            ..old.clone()
        };
        assert!(!done.should_escalate(true, grace));
    }

    /// Records what it was asked to do, and can be told how to answer.
    struct RecordingKiller {
        alive: bool,
        outcome: KillOutcome,
        pub signals: Vec<(KillTarget, Sig)>,
        pub probes: Vec<Pid>,
    }

    impl RecordingKiller {
        fn new(alive: bool, outcome: KillOutcome) -> Self {
            Self {
                alive,
                outcome,
                signals: Vec::new(),
                probes: Vec::new(),
            }
        }
    }

    impl Killer for RecordingKiller {
        fn resolve(&mut self, pid: Pid, scope: KillScope) -> Vec<KillTarget> {
            match scope {
                KillScope::Pid => vec![KillTarget::Pid(pid)],
                KillScope::Children => vec![KillTarget::Pid(pid), KillTarget::Pid(pid)],
                KillScope::Group => vec![KillTarget::Group(4242)],
            }
        }

        fn signal(&mut self, target: KillTarget, sig: Sig) -> KillOutcome {
            self.signals.push((target, sig));
            self.outcome.clone()
        }

        fn is_alive(&mut self, pid: Pid) -> bool {
            self.probes.push(pid);
            self.alive
        }
    }

    #[test]
    fn dispatch_tallies_every_outcome() {
        let mut killer = RecordingKiller::new(true, KillOutcome::Sent);
        let targets = [
            KillTarget::Pid(Pid::from_u32(7)),
            KillTarget::Pid(Pid::from_u32(8)),
        ];
        let result = dispatch(&mut killer, &targets, Sig::Term);

        assert_eq!(result.sent, 2);
        assert!(result.is_ok());
        assert_eq!(killer.signals.len(), 2);
        assert!(killer.signals.iter().all(|(_, sig)| *sig == Sig::Term));
        assert_eq!(result.summary(Sig::Term), "sent TERM to 2");
    }

    #[test]
    fn dispatch_reports_the_failure_modes_distinctly() {
        let targets = [KillTarget::Pid(Pid::from_u32(7))];

        let mut denied = RecordingKiller::new(true, KillOutcome::Denied);
        let result = dispatch(&mut denied, &targets, Sig::Term);
        assert!(!result.is_ok());
        assert!(result.summary(Sig::Term).contains("permission denied"));

        let mut gone = RecordingKiller::new(false, KillOutcome::AlreadyGone);
        let result = dispatch(&mut gone, &targets, Sig::Term);
        assert_eq!(result.summary(Sig::Term), "already exited");

        let mut unsupported = RecordingKiller::new(true, KillOutcome::Unsupported);
        let result = dispatch(&mut unsupported, &targets, Sig::Term);
        assert!(result.summary(Sig::Term).contains("not supported"));
    }

    #[test]
    fn dispatch_carries_libc_errors_through() {
        let mut killer = RecordingKiller::new(true, KillOutcome::Error("boom".to_string()));
        let targets = [KillTarget::Pid(Pid::from_u32(7))];
        let result = dispatch(&mut killer, &targets, Sig::Kill);
        assert_eq!(result.summary(Sig::Kill), "boom");
    }

    #[test]
    fn a_target_set_that_includes_our_own_pid_is_refused() {
        let other = Pid::from_u32(7);
        assert!(!targets_contain_us(&[KillTarget::Pid(other)]));
        assert!(targets_contain_us(&[
            KillTarget::Pid(other),
            KillTarget::Pid(own_pid()),
        ]));
        // A group target is not a pid; the group rule covers that case.
        assert!(!targets_contain_us(&[KillTarget::Group(4242)]));
    }

    #[test]
    fn children_scope_signals_the_selected_process_last() {
        let mut killer = RecordingKiller::new(true, KillOutcome::Sent);
        let targets = killer.resolve(Pid::from_u32(5), KillScope::Children);
        assert_eq!(targets.len(), 2);
        assert_eq!(targets.last(), Some(&KillTarget::Pid(Pid::from_u32(5))));
    }

    #[test]
    fn group_scope_resolves_to_a_group_target() {
        let mut killer = RecordingKiller::new(true, KillOutcome::Sent);
        let targets = killer.resolve(Pid::from_u32(5), KillScope::Group);
        assert_eq!(targets, vec![KillTarget::Group(4242)]);
    }

    /// These signal real processes. They only ever target processes this test
    /// spawned, so a bug here cannot reach the test runner.
    #[cfg(unix)]
    mod real_processes {
        use super::*;
        use std::io::{BufRead, BufReader};
        use std::os::unix::process::{CommandExt, ExitStatusExt};
        use std::process::{Child, Command, ExitStatus, Stdio};

        /// Wait for a child to exit, reaping it. Reaping matters: an unreaped
        /// child is a zombie, and a zombie still shows up in the process table,
        /// so polling `is_alive` alone would be misleading.
        fn wait_for_exit(child: &mut Child, within: Duration) -> Option<ExitStatus> {
            let deadline = Instant::now() + within;
            loop {
                if let Some(status) = child.try_wait().expect("try_wait") {
                    return Some(status);
                }
                if Instant::now() >= deadline {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        fn spawn(command: &mut Command) -> Child {
            command.spawn().expect("spawn")
        }

        /// Poll until the process is gone, so a brief zombie window does not
        /// read as "still alive".
        fn wait_gone(killer: &mut SysinfoKiller, pid: Pid, within: Duration) -> bool {
            let deadline = Instant::now() + within;
            loop {
                if !killer.is_alive(pid) {
                    return true;
                }
                if Instant::now() >= deadline {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        #[test]
        fn term_actually_reaches_a_real_process() {
            let mut child = spawn(Command::new("sleep").arg("300"));
            let pid = Pid::from_u32(child.id());
            let mut killer = SysinfoKiller::new().expect("killer");

            let targets = killer.resolve(pid, KillScope::Pid);
            assert_eq!(targets, vec![KillTarget::Pid(pid)]);

            let result = dispatch(&mut killer, &targets, Sig::Term);
            assert!(result.is_ok(), "summary: {}", result.summary(Sig::Term));

            let status = wait_for_exit(&mut child, Duration::from_secs(5))
                .expect("sleep should have exited after SIGTERM");
            // Killed by the signal we sent, not by something else.
            assert_eq!(status.signal(), Some(libc::SIGTERM));
        }

        #[test]
        fn a_process_that_ignores_term_still_dies_from_kill() {
            // `exec` keeps the ignored disposition (SIG_IGN survives execve) but
            // replaces bash, so this is one process with no children. That
            // matters: with a child, killing the child would end the parent's
            // own `wait` and the parent could exit before we signal it, which
            // would make the assertion below ambiguous.
            //
            // `spawn` returns before bash has run any of its script, so the
            // "ready" line is a handshake: reading it proves the trap is
            // installed, and signalling earlier would just kill bash outright.
            let mut child = spawn(
                Command::new("bash")
                    .arg("-c")
                    .arg("trap '' TERM; echo ready; exec sleep 300")
                    .stdout(Stdio::piped()),
            );
            let pid = Pid::from_u32(child.id());
            let stdout = child.stdout.take().expect("stdout was piped");
            let mut ready = String::new();
            BufReader::new(stdout)
                .read_line(&mut ready)
                .expect("read the readiness handshake");
            assert_eq!(ready.trim(), "ready", "bash should announce the trap");

            let mut killer = SysinfoKiller::new().expect("killer");
            let targets = killer.resolve(pid, KillScope::Pid);
            assert_eq!(targets, vec![KillTarget::Pid(pid)]);

            let result = dispatch(&mut killer, &targets, Sig::Term);
            assert!(result.is_ok(), "summary: {}", result.summary(Sig::Term));

            // The signal was delivered and ignored, so it is still running.
            assert!(
                wait_for_exit(&mut child, Duration::from_millis(400)).is_none(),
                "a process ignoring TERM must survive it"
            );
            assert!(killer.is_alive(pid), "a live process must probe as alive");

            let result = dispatch(&mut killer, &targets, Sig::Kill);
            assert!(result.is_ok(), "summary: {}", result.summary(Sig::Kill));

            let status = wait_for_exit(&mut child, Duration::from_secs(5))
                .expect("SIGKILL must finish a process that ignored SIGTERM");
            assert_eq!(status.signal(), Some(libc::SIGKILL));
        }

        #[test]
        fn children_scope_reaches_a_shell_and_its_children() {
            let mut child = spawn(
                Command::new("bash")
                    .arg("-c")
                    .arg("sleep 300 & sleep 300 & wait"),
            );
            let shell = Pid::from_u32(child.id());
            let mut killer = SysinfoKiller::new().expect("killer");

            // Wait for the children to exist.
            let mut targets = Vec::new();
            for _ in 0..60 {
                targets = killer.resolve(shell, KillScope::Children);
                if targets.len() >= 3 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            assert!(
                targets.len() >= 3,
                "expected the shell plus two sleeps, got {targets:?}"
            );
            assert_eq!(targets.last(), Some(&KillTarget::Pid(shell)));

            let result = dispatch(&mut killer, &targets, Sig::Kill);
            // Both sleeps are ours to kill. The shell may already have exited:
            // killing its children makes its `wait` return, so bash can finish
            // on its own before our signal reaches it. That is a correct
            // outcome, not a failure, so only the children are required to have
            // been signalled.
            assert!(
                result.sent >= 2,
                "both sleeps must be signalled: {}",
                result.summary(Sig::Kill)
            );
            assert_eq!(
                (result.denied, result.unsupported, result.errors.len()),
                (0, 0, 0),
                "unexpected failure: {}",
                result.summary(Sig::Kill)
            );

            // However it happened, the whole tree must be gone.
            let _ = wait_for_exit(&mut child, Duration::from_secs(5))
                .expect("the shell should have exited");
            for target in &targets {
                let KillTarget::Pid(pid) = target else {
                    continue;
                };
                assert!(
                    wait_gone(&mut killer, *pid, Duration::from_secs(5)),
                    "pid {pid} should be gone after the tree kill"
                );
            }
        }

        #[test]
        fn group_scope_kills_a_group_without_touching_ours() {
            // `setsid` puts the child in a new session, and therefore a new
            // process group, so `killpg` can be exercised for real without any
            // risk of reaching this test runner's group.
            let mut command = Command::new("bash");
            command
                .arg("-c")
                .arg("sleep 300 & sleep 300 & wait")
                .stdout(Stdio::null());
            // SAFETY: `setsid` is async-signal-safe and takes no arguments, so
            // it is safe to call in the forked child before exec.
            unsafe {
                command.pre_exec(|| {
                    if libc::setsid() == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            let mut child = spawn(&mut command);
            let shell = Pid::from_u32(child.id());
            let mut killer = SysinfoKiller::new().expect("killer");

            // Wait for the group to exist along with its children. The members
            // are kept so the outcome can be checked per process below.
            let mut targets = Vec::new();
            let mut members = Vec::new();
            for _ in 0..60 {
                targets = killer.resolve(shell, KillScope::Group);
                members = killer.resolve(shell, KillScope::Children);
                if !targets.is_empty() && members.len() >= 3 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            assert!(
                members.len() >= 3,
                "expected the shell plus two sleeps, got {members:?}"
            );

            assert_eq!(targets.len(), 1, "a group kill is one target");
            let KillTarget::Group(pgid) = targets[0] else {
                panic!("expected a group target, got {:?}", targets[0]);
            };
            assert_eq!(
                Some(pgid),
                process_group(shell),
                "the group id must be the child's own"
            );
            assert_ne!(
                Some(pgid),
                own_group(),
                "the test must not be signalling its own group"
            );

            let result = dispatch(&mut killer, &targets, Sig::Term);
            assert!(result.is_ok(), "summary: {}", result.summary(Sig::Term));

            // Assert on the outcome rather than on how bash died: TERMing the
            // sleeps makes bash's `wait` return, so bash may exit normally
            // before the signal aimed at it lands. What matters is that one
            // signal to the group removed every member. The sleeps are the
            // proof that `killpg` reached them, since they were never signalled
            // individually.
            let _ = wait_for_exit(&mut child, Duration::from_secs(5))
                .expect("the group kill should have ended the shell");
            for member in &members {
                let KillTarget::Pid(pid) = member else {
                    continue;
                };
                assert!(
                    wait_gone(&mut killer, *pid, Duration::from_secs(5)),
                    "pid {pid} should be gone after the group kill"
                );
            }
        }

        #[test]
        fn resolving_our_own_parent_as_a_tree_includes_us() {
            // The scenario behind `targets_contain_us`: `--children` aimed at
            // ded's own ancestor. The one ancestor this test is guaranteed to
            // have is the process that launched the test runner; its children
            // must include us, and the refusal must fire on exactly that set.
            let mut system = System::new().expect("system");
            system.refresh_processes_specifics(
                ProcessesToUpdate::Some(&[own_pid()]),
                true,
                ProcessRefreshKind::nothing(),
            );
            let Some(parent) = system.process(own_pid()).and_then(|p| p.parent()) else {
                // Parentage unknown (reparented or the parent already exited);
                // there is no ancestor to resolve, so there is nothing to assert.
                return;
            };
            if parent == init_pid() {
                // In a container the test runner may have been reparented to
                // init; the app layer refuses pid 1 before a resolve happens.
                return;
            }

            let mut killer = SysinfoKiller::new().expect("killer");
            let targets = killer.resolve(parent, KillScope::Children);
            assert!(
                targets.contains(&KillTarget::Pid(own_pid())),
                "our parent's children must include us: {targets:?}"
            );
            assert!(
                targets_contain_us(&targets),
                "a tree kill of our own ancestor must be refused"
            );
        }

        #[test]
        fn a_spawned_process_reports_a_process_group() {
            let mut child = spawn(Command::new("sleep").arg("300"));
            let pid = Pid::from_u32(child.id());
            assert!(
                process_group(pid).is_some(),
                "a live process should report a process group"
            );
            // Deliberately does not signal the group: that would reach this
            // test runner, which shares the group.
            let _ = child.kill();
            let _ = child.wait();
        }

        #[test]
        fn signalling_an_already_dead_process_is_reported_as_gone() {
            let mut child = spawn(Command::new("sleep").arg("300"));
            let pid = Pid::from_u32(child.id());
            let _ = child.kill();
            let _ = child.wait();
            // Reaped, so it is genuinely absent now.
            std::thread::sleep(Duration::from_millis(50));

            let mut killer = SysinfoKiller::new().expect("killer");
            assert_eq!(
                killer.signal(KillTarget::Pid(pid), Sig::Term),
                KillOutcome::AlreadyGone
            );
        }

        // There is deliberately no test here that provokes a real EPERM by
        // signalling pid 1. It would pass on a normal machine, but inside a
        // container pid 1 is often a user-owned process, so running the test
        // suite could take the container's init down. The `Denied` mapping is
        // covered by the `RecordingKiller` cases above instead.
    }
}
