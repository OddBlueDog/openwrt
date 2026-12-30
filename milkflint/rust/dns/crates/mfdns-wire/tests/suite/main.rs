//! `mfdns-wire` through its public interface: table-driven cases from the
//! RFCs, properties over generated and damaged messages, and a comparison
//! with a reference DNS parser.

#![cfg(test)]
#![expect(
    clippy::arithmetic_side_effects,
    reason = "the tests add up offsets into packets they built themselves"
)]
#![expect(
    clippy::shadow_unrelated,
    reason = "a test goes through its cases one after another under the same names"
)]

mod common;
mod differential;
mod properties;
mod query;
mod reply;
mod response;
mod rewrite;
