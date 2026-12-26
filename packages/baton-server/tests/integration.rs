//! One binary for all integration tests: linking and first launch dominate their cost.
//! Register new test files here; Cargo does not discover them (`autotests = false`).
mod agent_routes;
mod common;
mod credential_ids;
mod invalid_port;
mod orchestration;
mod pipeline_routes;
mod pipeline_workflows;
mod project_routes;
mod restart_api;
mod skill_routes;
mod task_routes;
mod version;
