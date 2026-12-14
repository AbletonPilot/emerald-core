//! Per-category optimization tip rules.
//!
//! Each rule inspects a [`SystemSnapshot`](super::SystemSnapshot) and pushes
//! zero or more [`Tip`](super::Tip) entries while adjusting the running health
//! score. The orchestrator ([`TipsEngine`](super::TipsEngine)) wires all rules
//! together in priority order.

pub mod battery;
pub mod cleanup;
pub mod disk;
pub mod maintenance;
pub mod memory;
pub mod security;
pub mod startup;
pub mod uptime;
