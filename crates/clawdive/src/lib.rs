//! clawdive: an open-source desktop agent for macOS that works with any model.
//!
//! The binary is a thin command line over this library:
//!
//! * [`config`]: settings and presets.
//! * [`llm`]: the model adapters (OpenAI-compatible and Anthropic).
//! * [`desktop`]: screenshots and input events.
//! * [`agent`]: the loop that ties them together.
//! * [`engine`]: the same loop driven by a host app over JSON Lines.
//! * [`mcp`]: the same loop offered to other agents as an MCP server.
//! * [`ui`]: progress, confirmations and questions.
//! * [`approval`]: approval prompts that reach the user's phone.
//!
//! The safety gate, coordinate mapping and action parsing live in the
//! separate, I/O-free `clawdive-core` crate.

pub mod agent;
pub mod approval;
pub mod config;
pub mod desktop;
pub mod engine;
pub mod llm;
pub mod mcp;
pub mod prompt;
pub mod ui;
