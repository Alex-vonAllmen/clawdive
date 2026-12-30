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
use crate::chain::{against as chain_against, names, number_after, Against, Fault, Follows, Walk};
use crate::geometry::{in_stop_corner, map_point, CoordSpace, Size};
use crate::policy::{
    authorize_in, command_risk, credential_risk, decide, file_risk, key_risk, listed_risk, Authorization,
    ConfirmMode, Decision, Facts, Reason, Risk,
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
    match kani::any::<u8>() % 14 {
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
        12 => Reason::WritesFile,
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
        breaks_are_text: kani::any(),
        file_covered: kani::any(),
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
// The chain of the approval log and of the record of tasks.
//
// A hash cannot be proved here: that SHA-256 gives two different inputs
// different results is an assumption about SHA-256, and the whole of what
// "tamper-evident" means rests on it. What can be proved is everything
// else: that, granted such a hash, the checks let through one file only,
// the one that was written.
//
// So the proofs use a hash for which the assumption holds by construction.
// The hash of an entry is the entry together with everything it follows
// on: the whole history. Two histories have the same hash exactly when
// they are the same history.
// ---------------------------------------------------------------------------

/// The most entries a file has in these proofs, written or forged.
const CHAIN: usize = 3;

/// What an entry holds apart from its hash: the number it carries and its
/// content. Both go into its hash.
type Body = (Option<u64>, u8);

/// What a chain starts from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Start {
    /// The first line of a file.
    Genesis,
    /// Lines from before the file was chained, by what they say.
    Earlier(u8),
}

/// The hash that cannot collide: where the chain started and every entry
/// since. Slots that are not in use are empty, so that two values are
/// equal exactly when the histories are.
#[derive(Clone, Copy, PartialEq, Eq)]
struct History {
    start: Start,
    bodies: [Body; CHAIN],
    count: usize,
}

/// A hash as an entry carries it, or the hash of a history longer than
/// any file here has room for, which therefore no entry carries.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ideal {
    Of(History),
    TooLong,
}

const EMPTY: Body = (None, 0);

/// The hash of `body` following on `follows`. `earlier` is what the lines
/// before the chain say, where there are such lines.
fn ideal_link(follows: Follows<'_, Ideal>, body: Body, earlier: u8) -> Ideal {
    let mut history = match follows {
        Follows::Genesis => History { start: Start::Genesis, bodies: [EMPTY; CHAIN], count: 0 },
        Follows::Earlier => History { start: Start::Earlier(earlier), bodies: [EMPTY; CHAIN], count: 0 },
        Follows::Entry(Ideal::Of(history)) => *history,
        Follows::Entry(Ideal::TooLong) => return Ideal::TooLong,
    };
    if history.count == CHAIN {
        return Ideal::TooLong;
    }
    history.bodies[history.count] = body;
    history.count += 1;
    Ideal::Of(history)
}

/// Any hash an entry can carry: any history, in the one form it has.
fn any_ideal() -> Ideal {
    let start = if kani::any() { Start::Genesis } else { Start::Earlier(kani::any()) };
    let count: usize = kani::any();
    kani::assume(count <= CHAIN);
    let mut bodies: [Body; CHAIN] = kani::any();
    let mut at = 0;
    while at < CHAIN {
        if at >= count {
            bodies[at] = EMPTY;
        }
        at += 1;
    }
    Ideal::Of(History { start, bodies, count })
}

/// A line of a file as someone might write it: with a hash or without,
/// and with whatever number, content and hash they like.
#[derive(Clone, Copy)]
struct Line {
    chained: bool,
    body: Body,
    hash: Ideal,
}

fn any_line() -> Line {
    Line { chained: kani::any(), body: (kani::any(), kani::any()), hash: any_ideal() }
}

/// The main property of the chain, for a file of up to [`CHAIN`] entries
/// written the way ClawDive writes it, and any file whatever of up to
/// [`CHAIN`] lines put in its place: lines with or without a hash, with
/// any numbers, any content and any hashes.
///
/// Granted a hash that does not collide:
///
/// * If the check of the chain finds nothing and the file ends where the
///   anchor says, then the file is the one that was written: the same
///   number of entries, each with the same number and the same content,
///   and no line besides. So an entry that was changed, taken out, put in,
///   moved or replaced, in any combination, with any attempt at repairing
///   the hashes, shows in one of the two checks.
/// * If the check finds nothing and the anchor's entry is in the file as
///   the anchor has it, with more after it, then everything up to that
///   entry is what was written: the file has only gone on.
/// * A file with fewer entries than the anchor names is reported as
///   missing exactly that many from its end.
#[kani::proof]
#[kani::unwind(5)]
fn only_the_file_that_was_written_passes_the_chain_and_its_anchor() {
    // The file as it was written, and its anchor.
    let length: usize = kani::any();
    kani::assume(1 <= length && length <= CHAIN);
    let mut written: [Body; CHAIN] = [EMPTY; CHAIN];
    let mut head = Ideal::TooLong;
    let mut number: Option<u64> = None;
    let mut at = 0;
    while at < length {
        number = Some(number_after(number));
        written[at] = (number, kani::any());
        let follows = if at == 0 { Follows::Genesis } else { Follows::Entry(&head) };
        head = ideal_link(follows, written[at], 0);
        at += 1;
    }
    let anchor = length as u64;
    assert!(number == Some(anchor));

    // The file as it is found.
    let lines: usize = kani::any();
    kani::assume(lines <= CHAIN);
    let found: [Line; CHAIN] = [any_line(), any_line(), any_line()];
    let earlier: u8 = kani::any();
    let mut walk = Walk::<Ideal>::default();
    let mut at = 0;
    while at < lines {
        let line = found[at];
        if line.chained {
            walk.entry(&line.hash, line.body.0, |follows| ideal_link(follows, line.body, earlier));
        } else {
            walk.unchained();
        }
        at += 1;
    }
    let entries =
        found[..lines].iter().filter(|line| line.chained).map(|line| (line.body.0, line.hash == head));
    let verdict = chain_against(walk.last(), anchor, names(entries, anchor));

    // Whether the first `length` lines found are the entries written.
    let mut begins_as_written = lines >= length;
    let mut at = 0;
    while begins_as_written && at < length {
        begins_as_written = found[at].chained && found[at].body == written[at];
        at += 1;
    }
    // Each case below does occur: the claims are not empty ones.
    kani::cover!(walk.intact() && verdict == Against::Matches);
    kani::cover!(walk.intact() && verdict == Against::Later(true));
    kani::cover!(walk.intact() && verdict == Against::Rewritten);
    kani::cover!(!walk.intact() && lines == length);
    if walk.intact() && verdict == Against::Matches {
        assert!(lines == length && begins_as_written);
    }
    if walk.intact() && verdict == Against::Later(true) {
        assert!(lines > length && begins_as_written);
    }
    if walk.intact() && walk.entries < anchor {
        assert!(verdict == Against::Missing(anchor - walk.entries));
    }
    // And the file that was written does pass.
    if lines == length && begins_as_written {
        let mut same_hashes = true;
        let mut follows_on = Ideal::TooLong;
        let mut at = 0;
        while at < length {
            let follows = if at == 0 { Follows::Genesis } else { Follows::Entry(&follows_on) };
            follows_on = ideal_link(follows, written[at], 0);
            same_hashes = same_hashes && found[at].hash == follows_on;
            at += 1;
        }
        if same_hashes {
            assert!(walk.intact() && verdict == Against::Matches);
        }
    }
}

/// What the walk along a chain reports, for any three lines and whatever
/// hash each entry would have to carry, with any numbers: nothing is
/// wrong exactly when no line without a hash comes after the chain has
/// begun, every entry carries the hash it must, and the entries are
/// numbered 1, 2, 3 in order. The walk hands each entry the right thing
/// to follow on: nothing, the lines before the chain, or the hash of the
/// entry before it. An intact chain ends at the number of its entries.
/// And no number makes the walk overflow, the largest included.
#[kani::proof]
#[kani::unwind(5)]
fn a_chain_is_intact_exactly_when_every_entry_follows_and_is_numbered_in_order() {
    // For each line: whether it carries a hash, the hash it carries, the
    // hash it would have to carry, and its number.
    let lines: [(bool, u8, u8, Option<u64>); CHAIN] = kani::any();
    let mut walk = Walk::<u8>::default();
    let mut as_it_should_be = true;
    let mut entries: u64 = 0;
    let mut before: Option<u8> = None;
    let mut earlier: u64 = 0;
    for (chained, carried, due, number) in lines {
        if !chained {
            let fault = walk.unchained();
            if before.is_some() {
                assert!(fault == Some(Fault::Unchained));
                as_it_should_be = false;
            } else {
                assert!(fault.is_none());
                earlier += 1;
            }
            continue;
        }
        let faults = walk.entry(&carried, number, |follows| {
            match (follows, before) {
                (Follows::Entry(hash), Some(last)) => assert!(*hash == last),
                (Follows::Genesis, None) => assert!(earlier == 0),
                (Follows::Earlier, None) => assert!(earlier > 0),
                _ => panic!("the entry was handed the wrong thing to follow on"),
            }
            due
        });
        entries += 1;
        assert!(faults[0].is_some() == (carried != due));
        assert!(faults[1].is_some() == (number != Some(entries)) || !as_it_should_be);
        as_it_should_be = as_it_should_be && carried == due && number == Some(entries);
        before = Some(carried);
    }
    assert!(walk.intact() == as_it_should_be);
    assert!(walk.entries == entries && walk.earlier_lines == earlier);
    if walk.intact() {
        assert!(walk.last() == entries);
        assert!(walk.head().map(|(_, hash)| *hash) == before);
    }
}

/// How a file is held against its anchor, for every length, every anchor
/// and either answer to whether the anchor's entry is in the file as the
/// anchor has it. A file passes as ending where the anchor says only if
/// it ends at that number with that hash. One that ends before it is
/// missing exactly the difference. And an entry that is not there as the
/// anchor has it is never passed over: the answer says so.
#[kani::proof]
fn a_file_is_held_against_its_anchor_by_number_and_hash() {
    let (last, anchor, same): (u64, u64, bool) = (kani::any(), kani::any(), kani::any());
    match chain_against(last, anchor, same) {
        Against::Matches => assert!(last == anchor && same),
        Against::Rewritten => assert!(last == anchor && !same),
        Against::Later(found) => assert!(last > anchor && found == same),
        Against::Missing(count) => assert!(last < anchor && count == anchor - last && count > 0),
    }
    // The number a new entry gets is the next one, where there is one.
    let before: Option<u64> = kani::any();
    let next = number_after(before);
    assert!(next >= 1);
    assert!(before.is_none_or(|before| before == u64::MAX || next == before + 1));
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

/// The rule for writing a file, for every mode, both facts and every
/// answer: a file is written unasked only where the user has said yes to
/// its folder in this task and the file is new or the task's own, and
/// confirmation being off. Otherwise it is asked about, written after a
/// yes and never after a no.
#[kani::proof]
fn a_file_is_written_unasked_only_where_the_user_said_yes_to_its_folder() {
    let mode = any_mode();
    let declared: bool = kani::any();
    let covered: bool = kani::any();
    let risk = file_risk(declared, covered);

    let must_ask = match mode {
        ConfirmMode::Always => true,
        ConfirmMode::Risky => declared || !covered,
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
