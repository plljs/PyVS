//! Poem test plugin. It exists only to exercise the plugin features of the host: UI slots, process
//! `/` commands, the "observe" and "takeover" chat modes and the chat write API. Every behaviour is
//! small, deterministic and leaves a visible trace, so a person (or a script) can check it.
//!
//! Layout: `host` is the client for the host-call channel, `state` the `settings.json` protocol,
//! `logic` the pure decisions (unit-tested), `server` the watcher thread that runs the actions.

pub mod host;
pub mod logic;
pub mod server;
pub mod state;
