//! Public surface for the signals feature.
//!
//! Implementation lives in `private/` and is gated behind the `signals` cargo
//! feature. With the feature off, `public.rs` provides no-op stubs so the OSS
//! build keeps compiling and behaves as if signals never fire.

/// Signal CRUD (validation + orchestration over the `db` layer). Ungated:
/// writing a signal row is a plain DB write; signal *processing* is what the
/// `signals` feature gates.
pub mod service;

/// A signal's typed output fields, stored and taken by the Signals API. Ungated like `service`.
pub mod fields;

#[cfg(feature = "signals")]
pub mod private;

#[cfg(not(feature = "signals"))]
mod public;

#[cfg(feature = "signals")]
pub use private::check_and_push_signals;

#[cfg(not(feature = "signals"))]
pub use public::check_and_push_signals;
