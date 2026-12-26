//! One binary for all integration tests: linking and first launch dominate their cost.
//! Register new test files here; Cargo does not discover them (`autotests = false`).
mod git_worktrees;
mod live_outcome;
