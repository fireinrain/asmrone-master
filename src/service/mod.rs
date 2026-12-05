//! Business orchestration.
//!
//! Talks to asmr.one over HTTP, drives the native downloader, and coordinates
//! file management and cloud sync. It may use the domain and storage modules.

pub mod api;
pub mod auth;
pub mod download;
pub mod error;
pub mod sync;
pub mod sync_download;
pub mod tracks;
pub mod transport;
