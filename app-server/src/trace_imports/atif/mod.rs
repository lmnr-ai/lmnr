//! ATIF, Harbor's Agent Trajectory Interchange Format (v1.x and v2.x), with
//! Laminar's lmnr-atif fields. Unlike the other sources there is nothing to connect to:
//! the caller sends the documents ([`upload`]). Design notes:
//! `docs/internal/trace-imports.md`.

pub mod convert;
pub mod document;
pub mod file;
mod messages;
mod reader;
pub mod upload;
mod v2;

#[cfg(test)]
mod tests;

pub const SOURCE_KIND: &str = "atif";
