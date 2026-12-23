//! Kani proof harnesses. Run with `cargo kani -p clawdive-core`.
//!
//! Each harness states a property over *all* inputs in its stated range and
//! the model checker either proves it or returns a counterexample. They cover
//! the gate, the token, coordinate mapping and the step budget. They do not
//! cover string handling (JSON, key names, shell patterns), which is tested
//! with unit and property tests instead.

use crate::action::{Action, Button, ModelPoint, Step};
use crate::apps::{
    asked_for, standing_of as app_standing_of, stands_for, verdict as app_verdict, Refused as AppRefused,
    Right, Standing as AppStanding, Use as AppUse, Verdict as AppVerdict,
};
use crate::batch::{plan, Held, Kind, MAX_BATCH};
use crate::budget::Budget;
use crate::geometry::{in_stop_corner, map_point, CoordSpace, Size};
use crate::policy::{
    authorize_in, command_risk, credential_risk, decide, key_risk, listed_risk, Authorization, ConfirmMode,
    Decision, Facts, Reason, Risk,
};
use crate::sites::{
    host_covers, labels, path_covers, standing_of as site_standing_of, strongest, verdict as site_verdict,
    Refused as SiteRefused, Standing as SiteStanding, Unlisted, Use as SiteUse, Verdict as SiteVerdict,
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

// ---------------------------------------------------------------------------
// The lists of sites and apps: what an entry covers, which entry decides,
// and what comes of it.
//
// What is proved here starts from a host and a path in the form they are
// compared in, and from an app's name made plain. Getting there, from an
// address as it is written to host and path and from a name to its plain
// form, is string handling that these proofs do not reach; it is tested.
// ---------------------------------------------------------------------------

/// The longest host, path, entry or name the matching is proved for, in
/// bytes. Every content of every length up to this is covered. The code
/// has no branch on a length, so nothing changes beyond it; the proof
/// itself stops here.
const TEXT: usize = 6;

/// An arbitrary text of up to [`TEXT`] bytes: its buffer and its length.
fn any_text() -> ([u8; TEXT], usize) {
    let bytes: [u8; TEXT] = kani::any();
    let length: usize = kani::any();
    kani::assume(length <= TEXT);
    (bytes, length)
}

fn any_unlisted() -> Unlisted {
    match kani::any::<u8>() % 3 {
        0 => Unlisted::Ask,
        1 => Unlisted::Allow,
        _ => Unlisted::Block,
    }
}

fn any_right() -> Right {
    if kani::any() {
        Right::Read
    } else {
        Right::Full
    }
}

fn any_right_or_none() -> Option<Right> {
    if kani::any() {
        Some(any_right())
    } else {
        None
    }
}

/// An entry of a list of sites covers a host exactly when it is that host
/// or the host ends in it with a dot in front, for every entry and every
/// host of up to [`TEXT`] bytes of any content.
///
/// So `example.com` covers `example.com` and `www.example.com`, and never
/// `notexample.com` or `example.com.evil.test`: an entry is never matched
/// in the middle of a host, nor by a host that only ends in its letters.
#[kani::proof]
#[kani::unwind(8)]
fn a_site_entry_covers_its_host_and_its_subdomains_and_nothing_else() {
    let ((host, h), (entry, e)) = (any_text(), any_text());
    let covers = host_covers(&entry[..e], &host[..h]);

    // The same, said without the library's own suffix test.
    let mut ends_in_it = e <= h;
    let mut at = 0;
    while ends_in_it && at < e {
        ends_in_it = host[h - e + at] == entry[at];
        at += 1;
    }
    let whole_or_after_a_dot = ends_in_it && (e == h || host[h - e - 1] == b'.');
    assert!(covers == (e == 0 || whole_or_after_a_dot));
}

/// The path of an entry covers a path exactly when it is that path or the
/// path goes on below it after a `/`, for every pair of up to [`TEXT`]
/// bytes. So `/rust-lang` never covers `/rust-language`.
#[kani::proof]
#[kani::unwind(8)]
fn a_site_entry_covers_its_path_and_what_is_below_it_and_nothing_else() {
    let ((path, p), (entry, e)) = (any_text(), any_text());
    let covers = path_covers(&entry[..e], &path[..p]);

    let mut starts_with_it = e <= p;
    let mut at = 0;
    while starts_with_it && at < e {
        starts_with_it = path[at] == entry[at];
        at += 1;
    }
    let whole_or_before_a_slash = starts_with_it && (e == p || path[e] == b'/');
    assert!(covers == (e == 0 || whole_or_before_a_slash));
}

/// Of two entries that cover the same host, the one that names more of it
/// counts as more specific. This is what lets `docs.google.com` on one
/// list overrule `google.com` on the other, whichever list each is on.
#[kani::proof]
#[kani::unwind(8)]
fn of_two_entries_that_cover_a_host_the_longer_is_the_more_specific() {
    let (host, h) = any_text();
    let (shorter, longer): (usize, usize) = (kani::any(), kani::any());
    kani::assume(1 <= shorter && shorter < longer && longer <= h);
    let host = &host[..h];
    let (short_entry, long_entry) = (&host[h - shorter..], &host[h - longer..]);
    kani::assume(host_covers(short_entry, host) && host_covers(long_entry, host));
    assert!(labels(long_entry) > labels(short_entry));
    // And the entry for every site is less specific than any that names one.
    assert!(labels(&[]) < labels(short_entry));
}

/// Which list decides, for every way three entries of each list can cover
/// a place or not, with any weights.
///
/// A place that no entry covers is on neither list. Otherwise it is
/// allowed exactly when some entry of the allow list that covers it is
/// more specific than every entry of the block list that covers it. In
/// every other case, a tie included, it is blocked: an entry of the block
/// list is overruled only by a more specific one, never by a second
/// entry, an equal one, or the order the lists are written in.
#[kani::proof]
#[kani::unwind(5)]
fn the_more_specific_entry_decides_and_a_tie_goes_to_the_block_list() {
    const ENTRIES: usize = 3;
    // For each entry: whether it covers the place, and its weight.
    let allow: [(bool, u8, u8); ENTRIES] = kani::any();
    let block: [(bool, u8, u8); ENTRIES] = kani::any();
    let weight = |entry: &(bool, u8, u8)| (entry.1 as usize, entry.2 as usize);
    let best = |list: &[(bool, u8, u8); ENTRIES]| strongest(list.iter().filter(|entry| entry.0).map(weight));
    let standing = site_standing_of(best(&allow), best(&block));

    let covered = allow.iter().any(|entry| entry.0) || block.iter().any(|entry| entry.0);
    assert!((standing == SiteStanding::Unlisted) == !covered);
    let outweighs_every_block =
        |one: &(bool, u8, u8)| one.0 && block.iter().all(|other| !other.0 || weight(one) > weight(other));
    let allowed = allow.iter().any(outweighs_every_block);
    assert!((standing == SiteStanding::Allowed) == allowed);
    assert!((standing == SiteStanding::Blocked) == (covered && !allowed));
}

/// What comes of a site's standing, this task's answers and the settings,
/// for every combination.
///
/// A blocked site is refused whatever else holds: no answer, no setting
/// and no browser makes it usable. A no given during the task is as final
/// for a site on neither list. A site is used unasked only if it is on the
/// allow list, or on neither list and the user said yes, or the setting
/// lets unlisted sites be used, or its question fell to a browser the user
/// listed for everything. Where only listed sites may be used, nobody is
/// asked. And that browser changes one thing only: a question into a yes.
#[kani::proof]
fn a_site_is_used_only_where_the_lists_or_the_user_allow_it() {
    let standing = match kani::any::<u8>() % 3 {
        0 => SiteStanding::Allowed,
        1 => SiteStanding::Blocked,
        _ => SiteStanding::Unlisted,
    };
    let of = SiteUse {
        standing,
        declined: kani::any(),
        granted: kani::any(),
        unlisted: any_unlisted(),
        own_browser: kani::any(),
    };
    let verdict = site_verdict(of);

    if standing == SiteStanding::Blocked {
        assert!(verdict == SiteVerdict::Refuse(SiteRefused::Blocked));
    }
    if standing == SiteStanding::Unlisted && of.declined {
        assert!(verdict == SiteVerdict::Refuse(SiteRefused::Declined));
    }
    if verdict == SiteVerdict::Free {
        let by_the_list = standing == SiteStanding::Allowed;
        let by_other_means = standing == SiteStanding::Unlisted
            && !of.declined
            && (of.granted
                || of.unlisted == Unlisted::Allow
                || (of.unlisted == Unlisted::Ask && of.own_browser));
        assert!(by_the_list || by_other_means);
    }
    if of.unlisted == Unlisted::Block {
        assert!(verdict != SiteVerdict::Ask);
        if standing == SiteStanding::Unlisted && !of.granted {
            assert!(matches!(verdict, SiteVerdict::Refuse(_)));
        }
    }
    let elsewhere = site_verdict(SiteUse { own_browser: false, ..of });
    if verdict != elsewhere {
        assert!(elsewhere == SiteVerdict::Ask && verdict == SiteVerdict::Free && of.own_browser);
    }
}

/// An entry of a list of apps stands for an app exactly when it is the
/// app's name or its identifier, byte for byte, for every entry, name and
/// identifier of up to [`TEXT`] bytes. An empty entry stands for no app,
/// and an app whose identifier is not known is not found through it.
#[kani::proof]
#[kani::unwind(8)]
fn an_app_entry_stands_for_an_app_only_by_its_name_or_its_identifier() {
    let ((entry, e), (name, n), (id, i)) = (any_text(), any_text(), any_text());
    let stands = stands_for(&entry[..e], &name[..n], &id[..i]);

    let same = |other: &[u8; TEXT], length: usize| {
        let mut same = e == length;
        let mut at = 0;
        while same && at < e {
            same = entry[at] == other[at];
            at += 1;
        }
        same
    };
    assert!(stands == (e > 0 && (same(&name, n) || (i > 0 && same(&id, i)))));
}

/// What comes of an app's standing, the right an action needs, this
/// task's answers and the settings, for every combination.
///
/// An app on the list of those never used is refused whatever else holds,
/// also when it is on the other list too. An app is used unasked only if
/// its listed right covers the action, or the user said yes during the
/// task to as much as is asked for, or it is on no list and the setting
/// lets unlisted apps be used. In particular an app listed for looking is
/// changed only after a yes to changing. A no to as much as is asked for
/// or less is final. In a run where nobody is asked, nothing is asked. And
/// what is asked for is what was decided on: everything for an app on no
/// list, the action's own right for a listed one.
#[kani::proof]
fn an_app_is_used_only_where_the_lists_or_the_user_allow_it() {
    let (prohibited, allowed) = (kani::any::<bool>(), any_right_or_none());
    let standing = app_standing_of(prohibited, allowed);
    // An app on both lists is prohibited; the lists say nothing else.
    assert!((standing == AppStanding::Prohibited) == prohibited);
    if !prohibited {
        assert!(standing == allowed.map_or(AppStanding::Unlisted, AppStanding::Allowed));
    }

    let of = AppUse {
        standing,
        needs: any_right(),
        declined: any_right_or_none(),
        granted: any_right_or_none(),
        unlisted: any_unlisted(),
        confined: kani::any(),
    };
    let verdict = app_verdict(of);
    let asked = asked_for(standing, of.needs);
    let listed_covers = matches!(standing, AppStanding::Allowed(right) if right.covers(of.needs));
    let said_no = of.declined.is_some_and(|declined| asked.covers(declined));
    let said_yes = of.granted.is_some_and(|granted| granted.covers(asked));

    if prohibited {
        assert!(verdict == AppVerdict::Refuse(AppRefused::Prohibited));
    }
    if verdict == AppVerdict::Free {
        let by_the_setting =
            standing == AppStanding::Unlisted && of.unlisted == Unlisted::Allow && !of.confined;
        assert!(!prohibited && (listed_covers || (!said_no && (said_yes || by_the_setting))));
    }
    if standing == AppStanding::Allowed(Right::Read) && of.needs == Right::Full && verdict == AppVerdict::Free
    {
        assert!(of.granted == Some(Right::Full));
    }
    if said_no && !listed_covers && !prohibited {
        assert!(verdict == AppVerdict::Refuse(AppRefused::Declined));
    }
    if let AppVerdict::Ask { needs, listed } = verdict {
        assert!(!of.confined && !said_no && !said_yes && !listed_covers);
        assert!(needs == asked && listed == allowed);
        assert!(listed.is_some() || of.unlisted == Unlisted::Ask);
    }
    if standing == AppStanding::Unlisted && of.unlisted == Unlisted::Block && !said_yes {
        assert!(matches!(verdict, AppVerdict::Refuse(_)));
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
