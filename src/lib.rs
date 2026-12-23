//! Shared library for zellij-cockpit.
//!
//! `types` is compiled for both the WASM plugin and the native helper (it is the
//! JSON contract piped between them). Everything else is native-only: it touches
//! syscalls / the filesystem and never compiles into the WASM sandbox.

pub mod types;

pub mod config;

/// The tab strip and the running-command marker. Native so it can be tested
/// without a WASM host; the plugin feeds it plain data.
pub mod bar;

/// Which panes are running a foreground shell command.
pub mod activity;

/// The helper runs of the bar: one at a time, and `metrics stuck` when no metrics come.
pub mod runs;

#[cfg(feature = "native")]
pub mod usage;

#[cfg(feature = "native")]
pub mod system;

#[cfg(feature = "native")]
pub mod claude;

#[cfg(feature = "native")]
pub mod codex;

#[cfg(feature = "native")]
pub mod pr;

/// Usage alerts for the notify hook: a level passed, a limit reset.
#[cfg(feature = "native")]
pub mod alert;

#[cfg(feature = "native")]
pub mod process;

/// The session tree of `cockpit-tree`.
#[cfg(feature = "native")]
pub mod tree;

/// Closing a pane from `cockpit-tree`.
#[cfg(feature = "native")]
pub mod close;

/// The pane preview of `cockpit-tree`.
#[cfg(feature = "native")]
pub mod preview;

/// Clickable links (OSC 8) and the clipboard (OSC 52) of `cockpit-tree`.
#[cfg(feature = "native")]
pub mod link;

/// Where `cockpit-tree` opens a link: here, or on the computer you SSH from.
#[cfg(feature = "native")]
pub mod opener;

/// The record and the plan of `cockpit-restart`.
#[cfg(feature = "native")]
pub mod restart;

/// The past Claude Code conversations of a folder, for `cockpit-tree`.
#[cfg(feature = "native")]
pub mod conversations;

/// `cockpit-setup`: the layout, theme, key and hooks of the README, set up safely.
#[cfg(feature = "native")]
pub mod setup;

/// The map page of a PR, for the `m` key of `cockpit-tree`.
#[cfg(feature = "native")]
pub mod map;

/// Answering a pane's question from `cockpit-tree`, safely.
#[cfg(feature = "native")]
pub mod answer;

/// The status file: a text on each repo row, and a count for the bar.
#[cfg(feature = "native")]
pub mod status;

/// The JSON report of `cockpit-tree --json`.
#[cfg(feature = "native")]
pub mod export;
