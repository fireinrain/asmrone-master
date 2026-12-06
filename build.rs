//! Stamp the compile time into the binary so `asmrone-master self show` can
//! report when the running build was produced.
//!
//! Only the raw epoch seconds are injected; formatting happens at runtime with
//! `chrono`, which the build script cannot use on its own. `SOURCE_DATE_EPOCH`
//! is honoured for reproducible builds, otherwise the wall clock is used.

use std::time::{SystemTime, UNIX_EPOCH};

fn main() {
    let epoch = std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or_else(now);

    println!("cargo:rustc-env=ASMRONE_BUILD_EPOCH={epoch}");
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}
