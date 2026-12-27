//! Pure, IO-free core of the terminal pane (emulator, key encoding, modal input).

pub mod ai;
pub mod config;
pub mod config_edit;
pub mod copy;
pub mod keys;
pub mod layout;
pub mod menu;
pub mod osc7;
pub mod pane;
pub mod prefix;
pub mod pty;
#[cfg(test)] mod scratch_tests;
