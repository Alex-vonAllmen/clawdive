//! Pure core of the clawdive desktop agent.
//!
//! Nothing in this crate touches the network, the screen or the keyboard. It
//! holds the parts whose correctness matters most and that can be checked
//! mechanically:
//!
//! * [`action`]: what a model may ask for, parsed and validated.
//! * [`batch`]: how much of a multi-action call may run on one screenshot.
//! * [`policy`]: which actions need a human's approval, and the only way to
//!   obtain an [`policy::Approved`] token that the platform layer will execute.
//! * [`control`]: which buttons and links are asked about by their label.
//! * [`apps`]: which apps the user's list covers, and what an action needs there.
//! * [`sites`]: which web sites the user's allow and block lists cover.
//! * [`geometry`]: screenshot sizing and model-to-screen coordinate mapping.
//! * [`keys`]: key-combination parsing.
//! * [`extract`]: pulling a JSON object out of free-form model text.
//! * [`budget`]: the step counter that bounds a run.
//!
//! The `proofs` module (compiled only under `cargo kani`) states the safety
//! properties as model-checking harnesses.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod action;
pub mod apps;
pub mod batch;
pub mod budget;
pub mod chain;
pub mod control;
pub mod extract;
pub mod geometry;
pub mod keys;
pub mod policy;
pub mod sites;

#[cfg(kani)]
mod proofs;
