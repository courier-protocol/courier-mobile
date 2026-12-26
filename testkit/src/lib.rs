//! Test kit of courier-mobile: a simulated Courier device, a simulated server, an HTTPS server on
//! the loopback interface, and a phone on simulated time.
//!
//! The device and the server run the code of the Courier repository with the applications of
//! `courier-sim`. The random numbers are deterministic. This crate MUST NOT be part of an app.
//!
//! [`SimDevice`], [`SimServer`] and [`TlsServer`] are exported with UniFFI, so the tests of the
//! Swift and the Kotlin adapter use the same device and server. [`World`] is for tests in Rust.

mod device;
mod server;
mod tls;
mod world;

pub use device::{Advertisement, DeviceOutput, SimDevice};
pub use server::{pair, SimServer};
pub use tls::{ServerMode, TlsServer};
pub use world::{received_bytes, World, NAME, START_UNIX_S};

uniffi::setup_scaffolding!();
// The library of the test kit contains the interface of the core.
courier_mobile_core::uniffi_reexport_scaffolding!();
