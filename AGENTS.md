# Contribution conventions

- Use Conventional Commits for all commit messages (for example, `feat: add pipeline configuration`, `fix: reject stale config updates`, or `docs: clarify schema migration`).
- When creating a pull request, include a closing reference to its issue (for example, `Closes #8`) in the PR description.
- Each Rust crate builds one integration-test binary. Register new files from `tests/` in its `tests/integration.rs`; Cargo does not discover them.
- Run the narrowest relevant tests after changes. For workspace-level Rust or UI changes, use the corresponding `mise` tasks where practical.

## CI checks

GitHub Actions runs these checks on pull requests. Run the matching `mise` tasks before opening a PR when practical:
- Rust: `mise run check-format-rust`, `mise run lint-rust`, `mise run test`, and `mise run build-rust`.
- Web: `mise run check-format-web`, `mise run lint-web`, `mise run check`, `mise run test-extensions`, and `mise run build-web`.

# Architecture and implementation guidelines

## Core structure

- Organize `baton-core` by responsibility: `domain/` contains business models and rules, `features/` contains use cases and application commands, and `ports/` contains contracts required by the core.
- Keep the domain independent of adapters and infrastructure. Do not add Pi, Bevy, HTTP, filesystem, or Git implementations to `baton-core`.
- Put adapter implementations in `baton-adapters`. Adapters implement core ports; the server is responsible for composing them.
- Runtime profiles are not part of the project model; agents carry their runtime and model configuration directly. Pi owns provider authentication. Never put secret material in project config, snapshots, run data, logs, or version control.

## Mediator and commands

- Use `medi-rs` in `baton-core` to expose feature use cases. Define each command as a typed Rust struct in its feature module, normally deriving `MediCommand` and specifying its return and error types where needed.
- Implement command handlers with `#[medi_handler]`. Register feature resources and command-to-handler mappings in that feature's `medi_module!` manifest.
- Commands represent application use cases, not individual helper functions. Keep domain rules in `domain/`; have feature handlers coordinate ports and domain logic.
- Compose the mediator and inject adapter resources in `baton-server`. HTTP routes should validate/translate HTTP input, dispatch with `state.mediator.send(...)`, and map results/errors to HTTP responses; they should not implement use cases or access repositories directly.

## Rust conventions

- Follow the existing crate and module patterns. Prefer explicit domain types and `Result`-based error handling; propagate useful context at boundaries rather than using `unwrap` or `expect` on recoverable failures.
- Keep async operations non-blocking where practical, and avoid holding locks across `.await` unless required. Add focused tests for changed behavior and failure paths.

## Web UI conventions

- Use the existing Svelte 5 and SvelteKit patterns: prefer runes for new reactive state, derive values with `$derived`, and reserve `$effect` for synchronization with external state. Follow existing route and data-loading conventions.
- Keep TypeScript types explicit at API and component boundaries; reuse generated API types instead of duplicating DTOs or bypassing checks with `any` or unchecked assertions.
- Use semantic HTML and accessible labels, keyboard interactions, and feedback for loading and error states.

- Keep the SvelteKit interface visually consistent: use shared components under `packages/baton-web/components/` for buttons, fields, status feedback, dialogs, panels, and resource selection. Do not introduce one-off route-local replacements for them.
- Use `ResourceSelect.svelte` (Bits UI) for application option pickers. Do not add native `<select>` controls to new or updated UI; extend the shared component when a picker needs a new presentation.
- Reuse the dark workspace design tokens and status semantics from `packages/baton-web/app.css`; do not hard-code divergent light-theme colors in route-local styles.

## API and runtime boundaries

- Keep HTTP DTOs and TypeScript generation in `baton-server` (under its API/DTO code), not in `baton-core`.
- Keep `AgentRuntime`, `AgentRuntimeFactory`, repository contracts, and worktree contracts in `baton-core` ports. Implement concrete runtimes, tools, plugins, persistence, and Git worktrees in `baton-adapters`.
- Keep agent and pipeline behavior generic. Do not hard-code roles such as `writer` or `reviewer`; represent workflow behavior through project configuration and transitions.
- Baton controls task/run lifecycle, pipeline transitions, and human pauses. The Pi CLI executes agents; it does not own Baton lifecycle policy.
- Task runs share one persistent worktree per task; different tasks use different worktrees. A worktree is not a sandbox: shell execution is not guaranteed to stay within it.
- The configured commit agent owns task-branch commits. Do not add automatic Baton commits or rewrite task-branch history as part of pipeline execution.
