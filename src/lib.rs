//! A terminal client for asmr.one.
//!
//! Layers are plain modules inside this single binary crate:
//! `cli`/`player` -> `service` -> `domain` <- `storage`.

pub mod cli;
pub mod domain;
pub mod player;
pub mod service;
pub mod storage;
