//! ShareDesk core: protocol, crypto/pairing, connection engine and the input
//! switching logic. Platform-specific capture/injection and clipboard access
//! live in `sharedesk-input` and `sharedesk-clipboard` and plug in through the
//! traits defined here.

pub mod clip;
pub mod config;
pub mod controller;
pub mod engine;
pub mod gamemode;
pub mod hotkey;
pub mod identity;
pub mod input;
pub mod layout;
pub mod net;
pub mod pairing;
pub mod proto;
pub mod update;
pub mod wol;

pub use sharedesk_discovery as discovery;
pub use sharedesk_transfer as transfer;
