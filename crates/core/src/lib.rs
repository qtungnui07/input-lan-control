//! ShareDesk core: protocol, crypto/pairing, connection engine and the input
//! switching logic. Platform-specific capture/injection and clipboard access
//! live in `sharedesk-input` and `sharedesk-clipboard` and plug in through the
//! traits defined here.

pub mod controller;
pub mod hotkey;
pub mod input;
pub mod layout;
