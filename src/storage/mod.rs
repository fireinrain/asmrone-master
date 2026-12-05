//! Persistence and infrastructure.
//!
//! Owns filesystem layout, configuration files, and SQLite repositories.
//! It depends on the pure domain module but never on the service module.

pub mod config;
pub mod db;
pub mod error;
pub mod files;
pub mod paths;
