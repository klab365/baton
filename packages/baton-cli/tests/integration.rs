//! One binary for all integration tests: linking and first launch dominate their cost.
//! Register new test files here; Cargo does not discover them (`autotests = false`).
mod common;
mod invalid_port;
mod version;
mod work_cli;
mod work_sessions;
