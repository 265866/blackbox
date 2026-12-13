//! Startup checks and on-demand updates share one release verifier and one setup handoff.

mod outcome;
mod policy;
mod release;
mod session;

pub(crate) use outcome::{Outcome, check, install, periodic, startup};
pub(crate) use policy::{Policy, policy, set_policy};
pub(crate) use session::{installing, session};
