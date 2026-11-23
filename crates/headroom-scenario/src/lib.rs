//! Scenario schema, limit snapshots, deterministic identities and ladder search.
//!
//! Nothing in this crate touches a Soroban host, the network or the clock.

pub mod canonical;
pub mod error;
pub mod identity;
pub mod ladder;
pub mod limits;
pub mod scenario;

pub use error::{Error, Result};
pub use limits::{LimitSnapshot, Limits};
pub use scenario::Scenario;
