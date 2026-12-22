//! Kani proof harnesses. Run with `cargo kani -p clawdive-core`.
//!
//! Each harness states a property over *all* inputs in its stated range and
//! the model checker either proves it or returns a counterexample. They cover
//! the gate, the token, coordinate mapping and the step budget. They do not
//! cover string handling (JSON, key names, shell patterns), which is tested
//! with unit and property tests instead.

use crate::action::{Action, Button, ModelPoint, Step};
use crate::batch::{plan, Held, Kind, MAX_BATCH};
use crate::budget::Budget;
use crate::geometry::{in_stop_corner, map_point, CoordSpace, Size};
use crate::policy::{
    authorize_in, command_risk, credential_risk, decide, key_risk, listed_risk, Authorization, ConfirmMode,
    Decision, Facts, Reason, Risk,
};

fn any_mode() -> ConfirmMode {
    match kani::any::<u8>() % 3 {
        0 => ConfirmMode::Always,
        1 => ConfirmMode::Risky,
        _ => ConfirmMode::Never,
    }
}

fn any_reason() -> Reason {
    match kani::any::<u8>() % 13 {
        0 => Reason::DeclaredByModel,
        1 => Reason::DeleteShortcut,
        2 => Reason::SendShortcut,
        3 => Reason::SessionShortcut,
        4 => Reason::ShellCommand,
        5 => Reason::LineBreak,
        6 => Reason::Command,
        7 => Reason::Control,
        8 => Reason::Site,
        9 => Reason::App,
        10 => Reason::Credential,
        11 => Reason::Private,
        _ => Reason::EveryAction,
    }
}

fn any_risk() -> Risk {
    if kani::any() {
        Risk::Routine
    } else {
        Risk::Consequential(any_reason())
    }
}

fn any_answer() -> Option<bool> {
    if kani::any() {
        None
    } else {
        Some(kani::any())
    }
}

/// Outside `Never` mode, a consequential desktop action executes only after
/// the user said yes.
#[kani::proof]
fn consequential_needs_a_yes() {
    let mode = any_mode();
    let risk = any_risk();
    let answer = any_answer();
    let decision = decide(mode, risk, true, answer);
    if decision == Decision::Execute && mode != ConfirmMode::Never && matches!(risk, Risk::Consequential(_)) {
        assert!(answer == Some(true));
    }
}

/// In `Always` mode, every desktop action executes only after a yes.
#[kani::proof]
fn always_mode_needs_a_yes_for_everything() {
    let risk = any_risk();
    let answer = any_answer();
    if decide(ConfirmMode::Always, risk, true, answer) == Decision::Execute {
        assert!(answer == Some(true));
    }
}

/// A no is final: no mode, risk or reason turns `Some(false)` into `Execute`
/// for an action the gate would have asked about.
#[kani::proof]
fn a_no_is_never_overridden() {
    let mode = any_mode();
    let risk = any_risk();
    if matches!(decide(mode, risk, true, None), Decision::Ask(_)) {
        assert!(decide(mode, risk, true, Some(false)) == Decision::Decline);
        assert!(decide(mode, risk, true, Some(true)) == Decision::Execute);
    }
}

/// The gate never declines on its own, and never asks twice.
#[kani::proof]
fn gate_is_well_formed() {
    let mode = any_mode();
    let risk = any_risk();
    let touches: bool = kani::any();
    assert!(decide(mode, risk, touches, None) != Decision::Decline);
    let answer: bool = kani::any();
    assert!(!matches!(decide(mode, risk, touches, Some(answer)), Decision::Ask(_)));
    if !touches {
        assert!(decide(mode, risk, touches, any_answer()) == Decision::Execute);
    }
}

// The token harnesses carry `#[kani::unwind(2)]`. An action can hold a
// command's list of arguments, and dropping a list is a loop. In these
// harnesses the action is never a command, so the loop never turns; the
// bound tells the model checker so, and it checks the claim: were the loop
// to run longer, the harness would fail, not pass.

/// Checks `authorize_in` end to end for one action: the user is asked
/// exactly when the mode, the model's declaration and, for a click, the
/// control under the pointer require it; a token is issued only after a
/// yes, and a no never yields a token.
///
/// The facts from outside the model are arbitrary. So this also shows that
/// a click on a control the desktop calls consequential is never performed
/// unasked while confirmation is on, whatever the model declared; that the
/// same holds for every action on a site or in an app that the user's
/// lists do not cover; and that the facts about commands and controls
/// change nothing for an action they are not about.
///
/// The action's variant is fixed by the caller, so the model checker does
/// not explore the string-parsing code that only key and text actions reach.
fn check_token(action: Action) {
    let mode = any_mode();
    let declared: bool = kani::any();
    let reply: bool = kani::any();
    let facts = Facts {
        marked_safe: kani::any(),
        on_consequential_control: kani::any(),
        unlisted_site: kani::any(),
        unlisted_app: kani::any(),
        credential_assigned: kani::any(),
    };
    let off_list = facts.unlisted_site || facts.unlisted_app;
    let on_control = matches!(action, Action::Click { .. }) && facts.on_consequential_control;
    let step = Step {
        action,
        declared_consequential: declared,
        note: None,
        lands_on: None,
        off_site: None,
        off_app: None,
        caution: None,
    };

    let mut asked: u8 = 0;
    let result = authorize_in(mode, step, facts, |_, _| {
        asked += 1;
        reply
    });

    assert!(asked <= 1);
    let must_ask = match mode {
        ConfirmMode::Always => true,
        ConfirmMode::Risky => declared || on_control || off_list,
        ConfirmMode::Never => false,
    };
    assert!((asked == 1) == must_ask);
    match result {
        Authorization::Approved(_) => assert!(!must_ask || reply),
        Authorization::Declined(_) => assert!(must_ask && !reply),
    }
}

/// The rule for a key that presses a control, for every mode, every risk
/// the key press has by itself, and every answer.
///
/// A press of Return or Space that the desktop says lands on a control
/// which sends, pays, deletes or publishes is asked about unless
/// confirmation is off. It runs after a yes and never after a no. And the
/// fact only ever adds a question: a key press that would be asked about
/// anyway still is, with the reason it had.
#[kani::proof]
fn a_key_that_presses_a_consequential_control_is_asked_about() {
    let mode = any_mode();
    let before = any_risk();
    let on_control: bool = kani::any();
    let risk = key_risk(before, on_control);

    if on_control {
        assert!(matches!(risk, Risk::Consequential(_)));
        if mode != ConfirmMode::Never {
            assert!(matches!(decide(mode, risk, true, None), Decision::Ask(_)));
            assert!(decide(mode, risk, true, Some(true)) == Decision::Execute);
            assert!(decide(mode, risk, true, Some(false)) == Decision::Decline);
        }
    } else {
        assert!(risk == before);
    }
    if let Risk::Consequential(_) = before {
        assert!(risk == before);
    }
}

/// The rule for the user's lists of sites and apps, for every mode, every
/// risk the action has by itself, and every answer.
///
/// An action on a site or in an app that the lists do not cover is asked
/// about unless confirmation is off. It runs after a yes and never after a
/// no. And the lists only ever add a question: an action that would be
/// asked about anyway still is, with the reason it had.
#[kani::proof]
fn what_the_lists_do_not_cover_is_asked_about() {
    let mode = any_mode();
    let before = any_risk();
    let unlisted_site: bool = kani::any();
    let unlisted_app: bool = kani::any();
    let risk = listed_risk(before, unlisted_site, unlisted_app);

    if unlisted_site || unlisted_app {
        assert!(matches!(risk, Risk::Consequential(_)));
        if mode != ConfirmMode::Never {
            assert!(matches!(decide(mode, risk, true, None), Decision::Ask(_)));
            assert!(decide(mode, risk, true, Some(true)) == Decision::Execute);
            assert!(decide(mode, risk, true, Some(false)) == Decision::Decline);
        }
    } else {
        assert!(risk == before);
    }
    if let Risk::Consequential(_) = before {
        assert!(risk == before);
    }
}

/// The rule for stored credentials, for every mode, declaration,
/// assignment and answer.
///
/// Filling one in is asked about unless confirmation is off, or the user
/// assigned the credential to the saved task that is running and neither
/// the model's declaration nor `Always` mode asks anyway. After a question
/// it happens only on a yes, and never after a no.
///
/// With confirmation off the gate asks about nothing; that a credential is
/// then not filled in at all unless it is assigned is the agent's rule,
/// applied before the gate, and is tested, not proved.
#[kani::proof]
fn a_credential_is_filled_in_unasked_only_for_the_task_it_was_given_to() {
    let mode = any_mode();
    let declared: bool = kani::any();
    let assigned: bool = kani::any();
    let risk = credential_risk(declared, assigned);

    let must_ask = match mode {
        ConfirmMode::Always => true,
        ConfirmMode::Risky => declared || !assigned,
        ConfirmMode::Never => false,
    };
    assert!(matches!(decide(mode, risk, true, None), Decision::Ask(_)) == must_ask);
    if must_ask {
        assert!(decide(mode, risk, true, Some(true)) == Decision::Execute);
        assert!(decide(mode, risk, true, Some(false)) == Decision::Decline);
    } else {
        assert!(decide(mode, risk, true, None) == Decision::Execute);
    }
}

/// The rule for commands, for every mode, declaration, mark and answer.
///
/// A command is asked about unless confirmation is off, or the user marked
/// it as safe and neither the model's declaration nor `Always` mode asks
/// anyway. It runs unasked in exactly those cases, runs after a question
/// only on a yes, and never after a no.
///
/// This proves the rule. That [`crate::policy::authorize_in`] applies it to
/// a `run` action is covered by tests rather than a proof, as for typed text
/// and key presses: the model checker does not get through the variants of
/// an action that carry strings.
#[kani::proof]
fn a_command_runs_unasked_only_where_the_user_marked_it_safe() {
    let mode = any_mode();
    let declared: bool = kani::any();
    let marked_safe: bool = kani::any();
    let risk = command_risk(declared, marked_safe);

    let must_ask = match mode {
        ConfirmMode::Always => true,
        ConfirmMode::Risky => declared || !marked_safe,
        ConfirmMode::Never => false,
    };
    assert!(matches!(decide(mode, risk, true, None), Decision::Ask(_)) == must_ask);
    if must_ask {
        assert!(decide(mode, risk, true, Some(true)) == Decision::Execute);
        assert!(decide(mode, risk, true, Some(false)) == Decision::Decline);
    } else {
        assert!(decide(mode, risk, true, None) == Decision::Execute);
    }
}

fn any_point() -> ModelPoint {
    ModelPoint { x: kani::any(), y: kani::any() }
}

/// The token rule for every click, including the rule that a click on a
/// control labelled as consequential is asked about.
#[kani::proof]
#[kani::unwind(2)]
fn token_requires_approval_for_clicks() {
    let button = match kani::any::<u8>() % 3 {
        0 => Button::Left,
        1 => Button::Right,
        _ => Button::Middle,
    };
    let count: u8 = kani::any();
    kani::assume((1..=3).contains(&count));
    check_token(Action::Click { at: any_point(), button, count });
}

/// The token rule for every pointer move.
#[kani::proof]
#[kani::unwind(2)]
fn token_requires_approval_for_moves() {
    check_token(Action::Move { at: any_point() });
}

/// The token rule for every drag.
#[kani::proof]
#[kani::unwind(2)]
fn token_requires_approval_for_drags() {
    check_token(Action::Drag { from: any_point(), to: any_point() });
}

/// The token rule for every scroll.
#[kani::proof]
#[kani::unwind(2)]
fn token_requires_approval_for_scrolls() {
    check_token(Action::Scroll { at: any_point(), dx: kani::any(), dy: kani::any() });
}

/// Whatever coordinates a model writes, and whatever the image and screen
/// sizes, the mapped point is on the screen.
#[kani::proof]
fn mapped_point_is_on_screen() {
    let point = ModelPoint { x: kani::any(), y: kani::any() };
    let image = Size { w: kani::any(), h: kani::any() };
    let screen = Size { w: kani::any(), h: kani::any() };
    kani::assume(screen.w >= 1 && screen.h >= 1);
    let space = if kani::any() { CoordSpace::ImagePixels } else { CoordSpace::Normalized1000 };

    let mapped = map_point(space, point, image, screen);
    assert!(mapped.x < screen.w);
    assert!(mapped.y < screen.h);
}

/// Mapping never panics or overflows, even for degenerate sizes.
#[kani::proof]
fn mapping_is_total() {
    let point = ModelPoint { x: kani::any(), y: kani::any() };
    let image = Size { w: kani::any(), h: kani::any() };
    let screen = Size { w: kani::any(), h: kani::any() };
    let space = if kani::any() { CoordSpace::ImagePixels } else { CoordSpace::Normalized1000 };
    let _ = map_point(space, point, image, screen);
    let _ = in_stop_corner(kani::any(), kani::any(), kani::any());
}

/// A budget of `max` steps yields exactly `max` ticks, numbered 1..=max.
#[kani::proof]
#[kani::unwind(10)]
fn budget_is_never_exceeded() {
    let max: u32 = kani::any();
    kani::assume(max <= 8);
    let mut budget = Budget::new(max);
    let mut granted: u32 = 0;
    for _ in 0..9u32 {
        match budget.tick() {
            Ok(step) => {
                granted += 1;
                assert!(step == granted);
            }
            Err(_) => assert!(budget.used() == max),
        }
        assert!(budget.used() <= budget.max());
    }
    assert!(granted == max);
}

/// The counter itself cannot overflow or exceed its maximum for any `max`.
#[kani::proof]
fn budget_tick_is_safe_for_any_state() {
    let max: u32 = kani::any();
    let mut budget = Budget::new(max);
    let first = budget.tick();
    assert!(first.is_ok() == (max > 0));
    assert!(budget.used() <= budget.max());
}

fn any_kind() -> Kind {
    match kani::any::<u8>() % 5 {
        0 => Kind::Aim,
        1 => Kind::Pointer,
        2 => Kind::Change,
        3 => Kind::Pause,
        _ => Kind::Terminal,
    }
}

/// For every batch of up to `MAX_BATCH + 1` actions of any kinds, the part
/// that may run obeys the batching rules:
///
/// * it is a prefix of the batch and never longer than `MAX_BATCH`;
/// * no action in it is aimed at the screen after an earlier one in it could
///   have changed the screen;
/// * `done` or `ask` appears in it only as the sole action;
/// * a non-empty batch always runs at least its first action;
/// * the rest is held back for a stated reason exactly when something is.
#[kani::proof]
#[kani::unwind(11)]
fn batches_never_act_on_a_stale_screen() {
    const N: usize = MAX_BATCH + 1;
    let mut kinds = [Kind::Pause; N];
    for kind in kinds.iter_mut() {
        *kind = any_kind();
    }
    let len: usize = kani::any();
    kani::assume(len <= N);
    let batch = &kinds[..len];

    let planned = plan(batch);

    assert!(planned.run <= len);
    assert!(planned.run <= MAX_BATCH);
    assert!((planned.run == len) == planned.held.is_none() || (len > 1 && batch[0] == Kind::Terminal));
    if len > 0 {
        assert!(planned.run >= 1);
    }

    let mut screen_changed = false;
    for index in 0..planned.run {
        let kind = batch[index];
        if kind.needs_current_screen() {
            assert!(!screen_changed);
        }
        if kind == Kind::Terminal {
            assert!(index == 0 && planned.run == 1);
        }
        if kind.may_change_screen() {
            screen_changed = true;
        }
    }

    // Whatever is held back is held back for a reason that is true.
    match planned.held {
        Some(Held::TooMany) => assert!(planned.run == MAX_BATCH && len > MAX_BATCH),
        Some(Held::ScreenChanged) => assert!(batch[planned.run].needs_current_screen() && screen_changed),
        Some(Held::TerminalNotFirst) => assert!(planned.run > 0 && batch[planned.run] == Kind::Terminal),
        Some(Held::AfterTerminal) => assert!(planned.run == 1 && batch[0] == Kind::Terminal && len > 1),
        None => assert!(planned.run == len),
    }
}
