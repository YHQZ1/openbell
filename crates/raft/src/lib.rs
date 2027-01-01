#![deny(
    clippy::arithmetic_side_effects,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::float_arithmetic,
    clippy::iter_over_hash_type
)]

mod election;
mod follower;
mod leader;
mod log;
mod message;
mod node;
mod random;

pub use log::Log;
pub use message::{Action, Append, Appended, Ballot, Batch, Id, Mark, Message, Proof, Source};
pub use node::Raft;

pub(crate) const HEARTBEAT: u64 = 50;
pub(crate) const SHORTEST_WAIT: u64 = 300;
pub(crate) const LONGEST_WAIT: u64 = 600;
pub const LEADER_PATIENCE: u64 = 600;
pub(crate) const MOST_IN_FLIGHT: usize = 8;
