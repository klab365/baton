# Project configuration

Project configuration lives in `.baton/`:

- `project.yml` holds the schema version and non-secret project ID.
- `agents/<id>.yml` holds one agent per file.
- `pipelines/<id>.yml` holds one pipeline per file.

The filename must match the object's `id`. Files are validated together before changes are saved; the revision token detects changes to any configuration file. Unchanged definitions retain their original formatting. Agent and pipeline files can be copied between projects, provided their references are available in the destination.

Agents contain `id`, `instructions`, `provider` (`pi` or `fake`), optional `model`, `skillIds`, and optional `allowedTools` for agent work tools. Baton injects `report_outcome` automatically as a required control tool; legacy `allowedTools` entries for it are ignored. `thinkingLevel` accepts `off`, `minimal`, `low`, `medium`, `high`, `xhigh`, or `max`. Pi forwards any configured level to its CLI with `--thinking`; it is applied by Pi according to that CLI's model/provider support. Legacy `rig` agents are readable but must be switched to `pi` before execution. Fake runtime rejects configured levels. These settings confirm only that Baton requested/forwarded the value, not that the provider applied it; unset preserves runtime defaults. Higher reasoning levels may increase latency/cost and do not guarantee better results. Baton does not expose reasoning text. Pi executes the installed `pi` CLI in the task worktree using Pi's locally configured authentication; Baton does not read or store Pi credentials. Pi is invoked headlessly (`--print --no-extensions --no-mcp`) in the task worktree, with the selected model and an explicit mapping of Baton tools to Pi built-ins (`shell`→`bash`, `list`→`ls`, `search`→`grep` and `find`). Pi uses its locally configured authentication; Baton does not read or store Pi credentials. Baton stores a separate Pi session per run and agent in the local vault and resumes it on subsequent invocations. Missing, invalid, or interrupted sessions require manual recovery; they are not silently replaced. Every pipeline agent receives Baton’s `report_outcome` control tool with that step’s configured outcomes, regardless of `allowedTools`. If no valid outcome is reported, Baton asks up to twice in the same session; exhaustion fails the step. Baton records setup metadata, but Pi's internal tool-call trace is not currently exposed. Cancellation kills the Pi process group on Unix, and pipe collection is bounded so a detached descendant cannot block the Baton run indefinitely; a process that deliberately escapes its process group may continue running after Baton reports the pipe timeout. The provider selects the agent runtime; a model is written as `model-provider/model-id`, for example `openai/gpt-4.1`. Credential IDs are references only; secrets and OAuth records remain in the local credential vault. Legacy `runtimeKind` and model objects are not supported; update old configuration and snapshots before loading them.

```yaml
id: builder
instructions: Implement the task.
provider: pi
model: openai/gpt-4.1
skillIds: []
```

Pipelines contain an `id` and a nonempty ordered `steps` array. Each step has a `type`: `agent` requires `agentId`, and agent steps may define a `prompt` for their specific task, `human` waits for a decision, and `shell` requires `command` and optionally accepts `timeoutSeconds`. Agent and shell steps may set `timeoutSeconds` from 1 to 86400; for an agent this bounds the entire step attempt, including agent rounds and report corrections. An agent without the field has no time limit; a shell step without it retains its 300-second default. On agent timeout, Pi and children in its process group are killed; deliberately detached processes, such as background services, keep running. Project tasks that start such a service must also stop it. Steps do not contain runtime or credential configuration. Transitions refer to step IDs within the pipeline.

```yaml
steps:
  - id: build
    name: Build
    type: agent
    agentId: builder
  - id: approval
    name: Approval
    type: human
  - id: test
    name: Test
    type: shell
    command: cargo test
```

Stored run snapshots use these step types. Older snapshots with implicit step types are converted when read and written in the new format on their next update.

Schema version 7 is current. The previous `.baton/config.json` format is not loaded automatically.
