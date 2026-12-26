//! One binary for all integration tests: linking and first launch dominate their cost.
//! Register new test files here; Cargo does not discover them (`autotests = false`).
mod agent_runtime_migration;
mod agents;
mod pipeline_engine;
mod project_config;
mod skills;
mod tasks;
