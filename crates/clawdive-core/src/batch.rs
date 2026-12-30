//! Which actions of a batch may run.
//!
//! A model may send several actions in one call. It chose them all while
//! looking at one screenshot, and that screenshot goes out of date as the
//! actions run. [`plan`] decides, before anything executes, how long a
//! prefix of the batch is safe to run on that one screenshot:
//!
//! * An action aimed at a screen position runs only if nothing before it in
//!   the batch could have changed the screen.
//! * `done` and `ask` run only as the first action, and nothing runs after
//!   them, so the model sees the result of its actions before it reports.
//! * At most [`MAX_BATCH`] actions run per call.
//!
//! The first action of a batch always runs, so a batch always makes
//! progress. These rules are checked for every possible batch in
//! `proofs.rs`. Each action that does run still goes through the approval
//! gate in [`crate::policy`] on its own.

use crate::action::Action;

/// Most actions run from one model call.
pub const MAX_BATCH: usize = 8;

/// What matters about an action for batching.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Aimed at a screen position, leaves the screen as it is (`move`).
    Aim,
    /// Aimed at a screen position and may change the screen (`click`,
    /// `drag`, `scroll`).
    Pointer,
    /// Not aimed, may change the screen (`type`, `key`, `open_app`).
    Change,
    /// Neither aimed nor changing (`wait`).
    Pause,
    /// Ends the model's turn (`done`, `ask`).
    Terminal,
}

impl Kind {
    /// Whether the action is aimed at a position in the last screenshot.
    pub fn needs_current_screen(self) -> bool {
        matches!(self, Kind::Aim | Kind::Pointer)
    }

    /// Whether the action may change what is on the screen.
    pub fn may_change_screen(self) -> bool {
        matches!(self, Kind::Pointer | Kind::Change)
    }
}

impl Action {
    /// The action's batching kind.
    pub fn kind(&self) -> Kind {
        match self {
            Action::Move { .. } => Kind::Aim,
            Action::Click { .. } | Action::Drag { .. } | Action::Scroll { .. } => Kind::Pointer,
            // A command may change anything, the screen included.
            Action::Type { .. }
            | Action::Key { .. }
            | Action::OpenApp { .. }
            | Action::Fill { .. }
            | Action::Save { .. }
            | Action::Run { .. } => Kind::Change,
            Action::Wait { .. } => Kind::Pause,
            Action::Ask { .. } | Action::Done { .. } | Action::UseScreen { .. } | Action::Send { .. } => {
                Kind::Terminal
            }
        }
    }
}

/// Why the rest of a batch is held back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Held {
    /// The next action is aimed at the screen, which earlier actions in the
    /// batch may have changed.
    ScreenChanged,
    /// The next action is `done` or `ask`, which only run first.
    TerminalNotFirst,
    /// The batch began with `done` or `ask`; nothing runs after those.
    AfterTerminal,
    /// The batch is longer than [`MAX_BATCH`].
    TooMany,
}

/// How much of a batch may run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    /// The first `run` actions may run, in order.
    pub run: usize,
    /// Why the remaining actions are held back. `None` if all may run.
    pub held: Option<Held>,
}

/// Plans a batch from the kinds of its actions.
pub fn plan(kinds: &[Kind]) -> Plan {
    let mut screen_changed = false;
    for (index, kind) in kinds.iter().enumerate() {
        if index >= MAX_BATCH {
            return Plan { run: index, held: Some(Held::TooMany) };
        }
        if *kind == Kind::Terminal {
            if index > 0 {
                return Plan { run: index, held: Some(Held::TerminalNotFirst) };
            }
            let held = if kinds.len() > 1 { Some(Held::AfterTerminal) } else { None };
            return Plan { run: 1, held };
        }
        if kind.needs_current_screen() && screen_changed {
            return Plan { run: index, held: Some(Held::ScreenChanged) };
        }
        if kind.may_change_screen() {
            screen_changed = true;
        }
    }
    Plan { run: kinds.len(), held: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Kind::*;

    #[test]
    fn keyboard_sequences_run_whole() {
        assert_eq!(plan(&[Change, Change, Change]), Plan { run: 3, held: None });
        assert_eq!(plan(&[Change, Pause, Change, Pause]), Plan { run: 4, held: None });
        assert_eq!(plan(&[]), Plan { run: 0, held: None });
    }

    #[test]
    fn a_click_may_lead_a_batch() {
        assert_eq!(plan(&[Pointer, Change, Change]), Plan { run: 3, held: None });
        assert_eq!(plan(&[Aim, Pointer, Change]), Plan { run: 3, held: None });
        assert_eq!(plan(&[Pause, Aim, Pointer]), Plan { run: 3, held: None });
    }

    #[test]
    fn nothing_is_aimed_at_a_stale_screen() {
        assert_eq!(plan(&[Change, Pointer]), Plan { run: 1, held: Some(Held::ScreenChanged) });
        assert_eq!(plan(&[Pointer, Pointer]), Plan { run: 1, held: Some(Held::ScreenChanged) });
        assert_eq!(plan(&[Pointer, Change, Aim, Change]), Plan { run: 2, held: Some(Held::ScreenChanged) });
    }

    #[test]
    fn done_and_ask_run_alone() {
        assert_eq!(plan(&[Terminal]), Plan { run: 1, held: None });
        assert_eq!(plan(&[Terminal, Change]), Plan { run: 1, held: Some(Held::AfterTerminal) });
        assert_eq!(plan(&[Change, Terminal]), Plan { run: 1, held: Some(Held::TerminalNotFirst) });
        assert_eq!(plan(&[Pause, Change, Terminal]), Plan { run: 2, held: Some(Held::TerminalNotFirst) });
    }

    #[test]
    fn long_batches_are_cut() {
        let long = [Change; MAX_BATCH + 3];
        assert_eq!(plan(&long), Plan { run: MAX_BATCH, held: Some(Held::TooMany) });
        assert_eq!(plan(&long[..MAX_BATCH]), Plan { run: MAX_BATCH, held: None });
    }

    #[test]
    fn action_kinds() {
        use crate::action::{Button, ModelPoint};
        let at = ModelPoint { x: 1, y: 1 };
        assert_eq!(Action::Move { at }.kind(), Aim);
        assert_eq!(Action::Click { at, button: Button::Left, count: 1 }.kind(), Pointer);
        assert_eq!(Action::Drag { from: at, to: at }.kind(), Pointer);
        assert_eq!(Action::Scroll { at, dx: 0, dy: 1 }.kind(), Pointer);
        assert_eq!(Action::Type { text: "a".into() }.kind(), Change);
        assert_eq!(Action::Key { keys: "a".into() }.kind(), Change);
        assert_eq!(Action::OpenApp { app: "a".into() }.kind(), Change);
        assert_eq!(Action::Wait { ms: 1 }.kind(), Pause);
        assert_eq!(Action::Ask { question: "q".into() }.kind(), Terminal);
        assert_eq!(Action::Done { summary: "s".into(), achieved: true }.kind(), Terminal);
    }
}
