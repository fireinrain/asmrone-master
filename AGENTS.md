# AGENTS.md — Production Rust Backend Guidelines

## 1. Workflow & Incremental Delivery

- **Plan before coding**: For non-trivial features, schema changes, or architectural refactors, outline a concise step-by-step plan and confirm key trade-offs before editing files.
- **Small, compilable steps**: Deliver one focused milestone at a time. Keep each change minimal, compilable, and verifiable rather than attempting a big-bang rewrite.
- **No scope creep**: Do not refactor unrelated modules, introduce speculative abstractions, or pre-build future phases unless explicitly requested.
- **Clarity before optimization**: Prioritize correctness, readability, and clean data flow first. Only introduce micro-optimizations, `unsafe`, parallelism, or SIMD when profiling or requirements justify it (while avoiding obvious algorithmic pitfalls like accidental O(n^2)).
- **Explain non-obvious trade-offs**: Briefly explain *why* when introducing complex Rust patterns (lifetimes, `Pin`, interior mutability, trait objects vs. generics, or lock choices).

## 2. Architecture & Layer Boundaries

- **Single crate, modular layout**: This is a small project, so it is one binary crate with internal modules rather than a workspace of crates. Do not split off member crates unless the project genuinely outgrows a single crate.
- **Strict separation of concerns**: Keep HTTP transport (`api`), business orchestration (`service`), pure domain models/rules (`domain`), persistence/external I/O (`storage`), and presentation (`cli`/`player`) decoupled as sibling modules.
- **Dependency direction**: `cli`/`player` -> `service` -> `domain` <- `storage`. Pure `domain` modules must never depend on `reqwest`, `rusqlite`, `ratatui`, or `rodio`.
- **Thin command handlers**: CLI commands only parse/validate input, invoke the service layer, and render output. Never write raw SQL or core business logic inside a command handler.
- **Explicit dependency injection**: Pass shared state and clients down as owned values or `Arc<...>` parameters. Never introduce global mutable singletons (`lazy_static`/`OnceLock` wrapping mutable state).

## 3. Error Handling & Safety

- **No `.unwrap()` in production paths**: Propagate fallible operations with `?`. Use `.expect("clear invariant reason")` only for provable invariants. `.unwrap()` is acceptable in unit tests.
- **Error crates**: Use `thiserror` for structured domain/library errors and `anyhow` (with `.context(...)`) at binary/CLI entrypoints.
- **Never swallow errors**: Do not silently discard `Result` values in cleanup, rollback, background tasks, or persistence paths; handle or log them explicitly.
- **Avoid `unsafe`**: Do not write `unsafe` unless strictly necessary. If unavoidable, isolate it in a minimal wrapper with a `// SAFETY:` comment documenting all invariants.

## 4. Idiomatic Rust & Performance Hygiene

- **Pragmatic borrowing**: Prefer borrowing (`&T`, `&str`, `&[T]`) over unnecessary allocations, and use `Cow<'_, str>` when ownership is conditional. Do not contort APIs with complex lifetimes when a cheap `.clone()` or `Arc` on a non-hot path keeps the code significantly simpler.
- **Make invalid states unrepresentable**: Use enums and newtypes for domain invariants. Prefer exhaustive `match` over catch-all `_` on internal enums so compiler checks catch new variants.
- **Clean functions**: Keep functions focused, use early returns to flatten nesting, and group >4–5 parameters into a typed request/config struct.
- **Lean dependencies**: Keep dependency versions declared once in the root `Cargo.toml`. Before adding a new crate, verify whether `std` or an existing dependency suffices, and briefly justify any addition.

## 5. Async, Concurrency & Lifecycle (Tokio)

- **Never block the executor**: Offload CPU-intensive work or blocking I/O to `tokio::task::spawn_blocking` (or `rayon` for CPU-bound data parallelism).
- **No std locks across `.await`**: Never hold a `std::sync::Mutex` or `RwLock` guard across an `.await` point. Prefer message passing (`tokio::sync::mpsc`) or narrow synchronous critical sections.
- **Backpressure & timeouts**: Prefer bounded channels over unbounded ones. Set explicit timeouts on all outbound network, RPC, and database calls.
- **Cancellation safety**: Account for dropped futures in `tokio::select!` and timed-out requests; ensure partial state updates cannot corrupt invariants.
- **Graceful shutdown**: Handle `SIGTERM`/`SIGINT` via a `CancellationToken` or shutdown signal—stop accepting new work, drain in-flight tasks, and flush buffered writes before exiting.
- **Structured logging**: Use `tracing` (`info!`, `warn!`, `error!`, `debug!`) with structured fields instead of `println!` / `dbg!`. Never log passwords, tokens, API keys, or PII.

## 6. Database (SQLite / rusqlite)

- **Forward-only schema changes**: Never rewrite an already-applied migration; always add a new forward migration (or a versioned `ALTER` step).
- **Parameterized queries only**: Never interpolate user input into SQL strings.
- **No external I/O inside transactions**: Never hold an open DB transaction or connection while making external HTTP calls.
- **Batching**: Batch high-frequency writes (single multi-row upsert) instead of looping single-row inserts.

## 7. HTTP Client Contracts & Security

- **Unified error mapping**: Map transport, decode, and remote-error failures through a single `ApiError` enum so callers get consistent, actionable messages. Never leak tokens or raw response bodies into user-facing output.
- **Remote response validation**: Treat the asmr.one API as untrusted input — validate status codes and the `error` field before deserializing into domain types.
- **Secrets management**: Load credentials from the user config file with restrictive permissions; never log passwords, tokens, or API keys.

## 8. Comments, Docs & Testing

- **Explain *why*, not *what***: Avoid tautological comments that restate code. Document invariants, protocol quirks, SQL indexing assumptions, and non-obvious concurrency decisions.
- **Concise doc comments**: Add brief `///` docs on public APIs describing behavior and error conditions; avoid verbose boilerplate unless requested.
- **Targeted, deterministic tests**: Write unit tests (`#[cfg(test)]`) for domain rules, parsers, state transitions, and edge cases. Isolate tests from live external networks; gate integration tests that require a real database behind a feature or `#[ignore]` with clear setup instructions.

## 9. Agent Tooling & Verification Gates

- **Context hygiene**: **NEVER** read `Cargo.lock`, `target/`, or generated build artifacts unless explicitly debugging a build/lockfile issue.
- **Incremental verification**:
  1. Fast loop during edits: `cargo check --all-targets`
  2. Scoped tests: `cargo test <module>::`
  3. Before finalizing a task:
    - `cargo test`
    - `cargo clippy --all-targets --all-features -- -D warnings`
    - `cargo fmt -- --check`
- **Clean handoff**: Remove debug prints, commented-out code, and unused imports before finishing.

## 10. Project Map & Stack (Customize Per Repo)

- **Layout** (single binary crate `asmrone-master`):
  - `src/domain` — Pure models, error types, and business rules (no I/O)
  - `src/storage` — SQLite repositories (rusqlite), config, filesystem paths
  - `src/service` — HTTP API client, downloader, file management, cloud sync
  - `src/player` — Ratatui player: audio engine, lyric rendering, cover art
  - `src/cli` — clap command definitions and thin command handlers
  - `src/main.rs` — binary entrypoint, tracing setup, runtime bootstrap
- **Core Stack**: `tokio`, `reqwest` (`rustls`), `rusqlite`, `ratatui` + `crossterm`, `ratatui-image`, `rodio`, `clap`, `serde`, `toml`, `thiserror`, `anyhow`, `tracing`