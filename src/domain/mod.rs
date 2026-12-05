//! Pure domain models and rules.
//!
//! This module contains no I/O: identifiers, API-facing data structures, and
//! pure transformations that higher layers depend on.

pub mod error;
pub mod filename;
pub mod filter;
pub mod id;
pub mod lrc;
pub mod models;
pub mod vtt;

pub use error::{DomainError, Result};
