//! clawdive: an open-source desktop agent for macOS that works with any model.
//!
//! The binary is a thin command line over this library:
//!
//! * [`config`]: settings and presets.
//! * [`llm`]: the model adapters (OpenAI-compatible and Anthropic).
//! * [`derive`]: from a recording of a person doing a task to the task's steps.
//! * [`credentials`]: sign-in details the agent fills in and no model sees.
//! * [`desktop`]: screenshots and input events.
//! * [`agent`]: the loop that ties them together.
//! * [`engine`]: the same loop driven by a host app over JSON Lines.
//! * [`mcp`]: the same loop offered to other agents as an MCP server.
//! * [`keyframes`]: the frames of a screen recording that differ from each other.
//! * [`lists`]: the user's lists of web sites and apps, and the answers of one task.
//! * [`outline`]: a window as text, for working without a screenshot.
//! * [`privacy`]: blanking secrets in text before it leaves the Mac.
//! * [`saved`]: tasks kept as a name and steps, to be carried out again.
//! * [`schedule`]: saved tasks that start by themselves, and what is due.
//! * [`settings`]: reading and changing the config file for the app's settings window.
//! * [`settle`]: telling when the screen has stopped changing after an action.
//! * [`ui`]: progress, confirmations and questions.
//! * [`approval`]: approval prompts that reach the user's phone.
//! * [`commands`]: command-line tools used in place of the screen.
//! * [`catalogue`]: the tools ClawDive knows, and the user's choice among them.
//!
//! The safety gate, coordinate mapping and action parsing live in the
//! separate, I/O-free `clawdive-core` crate.

pub mod agent;
pub mod approval;
pub mod auditchain;
pub mod calibrate;
pub mod catalogue;
pub mod commands;
pub mod completion;
pub mod config;
pub mod credentials;
pub mod derive;
pub mod desktop;
pub mod engine;
pub mod keyframes;
pub mod lists;
pub mod llm;
pub mod mcp;
pub mod outline;
pub mod pointer;
pub mod privacy;
pub mod privacycheck;
pub mod prompt;
pub mod record;
pub mod saved;
pub mod savefile;
pub mod schedule;
pub mod screenguard;
pub mod scripts;
pub mod secrets;
pub mod service;
pub mod settings;
pub mod settle;
pub mod ui;
pub mod update;
pub mod voice;
pub mod web;
