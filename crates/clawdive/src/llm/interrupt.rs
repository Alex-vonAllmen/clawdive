//! Giving up on a request while it waits for the model.
//!
//! A model call can take minutes, and on a network that has gone away it
//! takes as long as its time limit allows. A person who presses Stop, or
//! an agent that calls `stop_task`, must not have to wait for that.
//!
//! The one who can say whether a stop was asked for is the desktop a task
//! runs on, and the one who waits is the HTTP client, several calls below
//! the task and with no knowledge of it. They meet here: for as long as a
//! task runs, its thread holds a watch, a question that can be put at any
//! time, and a request that waits on that thread puts it every moment.
//!
//! The watch belongs to the thread, so a task's stop reaches that task's
//! requests and no others. A request made where no watch is held, the
//! doctor's or a transcription, waits as it always did.

use std::cell::RefCell;

/// Asked while a request waits: whether the task is to stop.
pub type StopWatch = Box<dyn FnMut() -> bool>;

struct Held {
    ask: Option<StopWatch>,
    /// The answer was yes once. It stays yes: a task that was told to
    /// stop does not start another request.
    fired: bool,
}

thread_local! {
    static WATCH: RefCell<Option<Held>> = const { RefCell::new(None) };
}

/// Holds the watch of the task that runs on this thread. Dropping it lets
/// go of the watch.
pub struct Watching(());

/// Takes `ask` as this thread's watch until the returned value is
/// dropped. With `None` there is nothing to ask, and requests wait as
/// they would without a watch.
pub fn hold(ask: Option<StopWatch>) -> Watching {
    WATCH.with(|watch| *watch.borrow_mut() = Some(Held { ask, fired: false }));
    Watching(())
}

impl Drop for Watching {
    fn drop(&mut self) {
        WATCH.with(|watch| *watch.borrow_mut() = None);
    }
}

/// Whether requests on this thread can be given up on at all.
pub fn watching() -> bool {
    WATCH.with(|watch| watch.borrow().as_ref().is_some_and(|held| held.fired || held.ask.is_some()))
}

/// Whether the task on this thread is to stop. Puts the question to its
/// watch, unless that has said yes before.
pub fn wanted() -> bool {
    // The question is taken out while it is put, so that whatever it does
    // may come back here without finding the watch borrowed.
    let ask = WATCH.with(|watch| match watch.borrow_mut().as_mut() {
        Some(held) if !held.fired => held.ask.take(),
        _ => None,
    });
    let Some(mut ask) = ask else { return fired() };
    let yes = ask();
    WATCH.with(|watch| {
        if let Some(held) = watch.borrow_mut().as_mut() {
            held.fired = yes;
            held.ask = Some(ask);
        }
    });
    yes
}

/// Whether the watch on this thread has said that the task is to stop.
pub fn fired() -> bool {
    WATCH.with(|watch| watch.borrow().as_ref().is_some_and(|held| held.fired))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn without_a_watch_nothing_is_asked_and_nothing_stops() {
        assert!(!watching());
        assert!(!wanted());
        assert!(!fired());
        let held = hold(None);
        assert!(!watching());
        assert!(!wanted());
        drop(held);
    }

    #[test]
    fn a_watch_is_asked_until_it_says_yes_and_then_stays_yes() {
        let asked = Rc::new(Cell::new(0));
        let count = asked.clone();
        let held = hold(Some(Box::new(move || {
            count.set(count.get() + 1);
            count.get() >= 3
        })));
        assert!(watching());
        assert!(!wanted());
        assert!(!fired());
        assert!(!wanted());
        assert!(wanted());
        assert!(fired());
        // Not asked again.
        assert!(wanted());
        assert_eq!(asked.get(), 3);
        drop(held);
        // The next task on this thread starts clean.
        assert!(!fired());
        assert!(!watching());
    }

    #[test]
    fn a_watch_belongs_to_its_thread() {
        let _held = hold(Some(Box::new(|| true)));
        assert!(wanted());
        let elsewhere = std::thread::spawn(|| (watching(), wanted(), fired())).join().unwrap();
        assert_eq!(elsewhere, (false, false, false));
    }

    #[test]
    fn a_watch_may_ask_about_the_watch() {
        let _held = hold(Some(Box::new(|| {
            // Whatever a watch calls must not find it borrowed.
            let _ = watching();
            let _ = fired();
            !wanted()
        })));
        assert!(wanted());
    }
}
