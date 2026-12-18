//! Firearm finite state machine, persistent item state, shooter runtime state,
//! attachment modifier cache, reload/bolt/aux actions, and client input interception.

pub mod attachment_cache;
pub mod aux_actions;
pub mod input;
pub mod item_state;
pub mod reload_bolt;
pub mod service;
pub mod shoot;
pub mod shooter_state;
pub mod speed_modifier;
