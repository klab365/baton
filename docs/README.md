# Baton documentation

Baton is a Software Factory Runtime. You define your development process in YAML, and Baton runs it with AI agents, automated checks and human decisions.

## Start here

1. [Install the CLI](../Readme.md#install-the-cli).
2. [Run your first factory](getting-started.md): agents, a pipeline and a task, step by step.
3. [Try the launch demo](../examples/launch-demo/): a failing check goes back to the builder, and a human approves the result.

## Define the workflow

A pipeline is a YAML file in `.baton/pipelines/`. Each step names the outcomes it accepts and where they lead:

```yaml
  transitions:
  - outcome: completed
    to: review
  - outcome: failed
    to: build
```

- [Pipelines](pipelines.md): agent, shell and human steps, and attempt limits
- [Workflow transitions](workflow-transitions.md): outcomes, handoffs and human decisions
- [Pipeline execution](pipeline-execution.md): how steps, loops and routes interact
- [Project configuration](project-configuration.md): the files in `.baton/`
- [Skills](skills.md): reusable agent instructions

## Run and operate

- [User guide](user-guide.md): the UI, the CLI and troubleshooting
- [Tasks](tasks.md): task worktrees and their lifecycle
- [Work in an existing session](session-work.md): step through a pipeline from Pi, Claude Code or Codex
- [Runtime authentication](local-provider-storage.md): where sign-in and session data live
- [Run cost estimates](run-cost-estimates.md)

## Work on Baton

- [Architecture](architecture.md) and [runtime orchestration](orchestration.md)
- [Testing](testing.md)
- [Releases](releases.md)
- [Launch texts](launch.md)

A worktree is **not a sandbox**. Agents and shell steps run with the permissions of the Baton process; see [files, configuration and security](user-guide.md#files-configuration-and-security).
