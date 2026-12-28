//! Command line surface.

use std::time::Duration;

use clap::Parser;

use crate::kill::{KillScope, Sig};

const AFTER_HELP: &str = "\
Keys:
  up / down, ctrl-p / ctrl-n   move the selection
  pageup / pagedown            move a page at a time
  left / right, home / end     move the filter cursor
  backspace / delete           edit the filter
  ctrl-u                       clear the filter
  ctrl-r                       refresh now (works while the list is frozen)
  ctrl-s                       reset the sort to busiest-first
  enter                        kill the selected process
  esc                          clear the filter, or quit when it is empty
  ctrl-c                       quit

Mouse:
  click a column header to sort by it; click it again to flip the direction
  click a row to select it; the wheel moves the selection

The filter searches the process name and its full command line. Space-separated
words must all match, so `server node` finds the node process running server.js.
A word may carry an operator: ^ anchors to a word start, $ to the word end,
' matches a substring exactly rather than as a subsequence, and ! negates it.
Escape an operator with \\ to search for it literally.

While the filter is non-empty the list is frozen: new processes are held back so
rows cannot shift under the cursor. ctrl-r applies them anyway.

With --quit-after-kill the interface closes itself as soon as the process is
gone, and reports what it killed on the way out.";

#[derive(Debug, Parser)]
#[command(
    name = "ded",
    version,
    about = "Fuzzy-find a running process and kill it",
    after_help = AFTER_HELP
)]
pub struct Args {
    /// Signal the selected process and all of its descendants
    #[arg(long, conflicts_with = "group")]
    pub children: bool,

    /// Signal the selected process's whole process group
    #[arg(long, conflicts_with = "children")]
    pub group: bool,

    /// Kill without asking for confirmation
    #[arg(short = 'y', long)]
    pub yes: bool,

    /// Quit as soon as the selected process has been killed
    #[arg(long, short = 'o', visible_alias = "os")]
    pub quit_after_kill: bool,

    /// Signal to send first: TERM, KILL, INT, HUP, QUIT, USR1, USR2, or a number
    #[arg(long, value_name = "SIGNAL", default_value = "TERM", value_parser = parse_signal)]
    pub signal: Sig,

    /// Escalate to KILL this many milliseconds after the first signal (0 disables)
    #[arg(long, value_name = "MS", default_value_t = 2000)]
    pub escalate_after: u64,

    /// How often to poll for processes, in milliseconds
    #[arg(long, value_name = "MS", default_value_t = 1500)]
    pub interval: u64,
}

fn parse_signal(text: &str) -> Result<Sig, String> {
    Sig::parse(text).ok_or_else(|| {
        let names: Vec<&str> = Sig::ALL.iter().map(|sig| sig.name()).collect();
        format!(
            "unknown signal `{text}`; expected one of {}",
            names.join(", ")
        )
    })
}

impl Args {
    pub fn scope(&self) -> KillScope {
        if self.children {
            KillScope::Children
        } else if self.group {
            KillScope::Group
        } else {
            KillScope::Pid
        }
    }

    pub fn escalate_after(&self) -> Duration {
        Duration::from_millis(self.escalate_after)
    }

    /// Floored so a `--interval 0` cannot spin the polling thread.
    pub fn interval(&self) -> Duration {
        Duration::from_millis(self.interval.max(50))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_scope_is_just_the_pid() {
        let args = Args::parse_from(["ded"]);
        assert_eq!(args.scope(), KillScope::Pid);
        assert!(!args.yes);
        assert_eq!(args.signal, Sig::Term);
    }

    #[test]
    fn scope_flags_select_their_scope() {
        assert_eq!(
            Args::parse_from(["ded", "--children"]).scope(),
            KillScope::Children
        );
        assert_eq!(
            Args::parse_from(["ded", "--group"]).scope(),
            KillScope::Group
        );
    }

    #[test]
    fn scope_flags_conflict() {
        assert!(Args::try_parse_from(["ded", "--children", "--group"]).is_err());
    }

    #[test]
    fn signal_accepts_names_prefixes_and_numbers() {
        assert_eq!(
            Args::parse_from(["ded", "--signal", "KILL"]).signal,
            Sig::Kill
        );
        assert_eq!(
            Args::parse_from(["ded", "--signal", "sigint"]).signal,
            Sig::Int
        );
        assert!(Args::try_parse_from(["ded", "--signal", "NOPE"]).is_err());
    }

    #[test]
    fn interval_has_a_floor() {
        assert_eq!(
            Args::parse_from(["ded", "--interval", "0"])
                .interval()
                .as_millis(),
            50
        );
        assert_eq!(
            Args::parse_from(["ded", "--interval", "2000"])
                .interval()
                .as_millis(),
            2000
        );
    }

    #[test]
    fn yes_flag_skips_confirmation() {
        assert!(Args::parse_from(["ded", "-y"]).yes);
        assert!(Args::parse_from(["ded", "--yes"]).yes);
    }

    #[test]
    fn quit_after_kill_is_off_by_default_and_has_short_and_long_aliases() {
        assert!(!Args::parse_from(["ded"]).quit_after_kill);
        assert!(Args::parse_from(["ded", "--quit-after-kill"]).quit_after_kill);
        assert!(Args::parse_from(["ded", "--os"]).quit_after_kill);
        assert!(Args::parse_from(["ded", "-o"]).quit_after_kill);
    }
}
