# Runtime orchestration

Baton owns pipeline routing, worktrees, human decisions and durable state. `AgentRuntime` is the generic outbound port; adapters live in `baton-adapters`. Each agent selects its runtime and may override its default model. Pipeline steps select only an agent or a human decision.

## Agent runtime configuration

Agents are configured in the **Agents** UI. The runtime owns provider authentication; Baton does not need the provider's credentials. Leave the model unset to use the runtime's default.

The managed coding-agent runtime is `pi`, which executes the local Pi CLI through the turn contract. `fake` is a deterministic offline runtime intended for tests; it is explicitly selected and returns `agentId: input` without contacting a model.

Schema-v6 runtime profiles are migrated to direct agent settings on read. A profile shared by multiple agents is copied to each of them and then removed from the v7 configuration.

## Project instructions

Pi loads `AGENTS.md` and `CLAUDE.md` from the worktree and its parent directories, and from its own agent directory, into the agent's context. Baton does not inject project instructions itself. Files in the worktree are not a security boundary.

## Execution boundaries

Each task owns one worktree at `<absolute Git common directory>/baton-worktrees/<task-id>` on branch `baton/task-<task-id>`. Its sequential runs reuse that workspace; different tasks have independent worktrees and may run in parallel. Legacy run-owned worktrees are promoted when an older task is started again. Completion or deletion of the task explicitly cleans up its worktree. Exclusive reservations and ownership receipts prevent unsafe reuse. Runtime adapters must use that workspace as their working directory and never change the process-global current directory.

A worktree is an orchestration boundary, not an operating-system sandbox. The embedded runtime integration must document and enforce its own tool, process, network and credential boundaries. Use a container, VM or dedicated OS user when stronger isolation is required.
