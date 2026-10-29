//! Deterministic test doubles for `sql-ring`.
//!
//! The pool and every driver are generic over a clock and a transport, so the
//! whole stack can be tested without sleeping, without a database and without a
//! kernel:
//!
//! * [`ManualClock`] – time only moves when the test calls
//!   [`ManualClock::advance`];
//! * [`MockDriver`] – a [`Driver`](sql_ring_core::Driver) that creates
//!   in-memory connections and counts every lifecycle call;
//! * [`Duplex`] – an in-memory, completion-based byte stream that implements
//!   [`Io`](sql_ring_core::Io) and lets a test play the server.
//!
//! Nothing in this crate is used by production code.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod clock;
mod driver;
mod io;

pub use self::clock::{ManualClock, ManualSleep};
pub use self::driver::{MockConnection, MockDriver, MockError};
pub use self::io::Duplex;
pub use futures_executor::block_on;
