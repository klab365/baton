# Getting started: build a Software Factory

This guide builds a small pipeline with planning, implementation, independent review, human approval and a commit. The complete example, including system prompts and transitions, is in [`examples/demo/.baton/`](../examples/demo/.baton/); its skills are in [`examples/demo/.agents/skills/`](../examples/demo/.agents/skills/).

The example uses Pi's configured default model. Sign in and configure that default in your local Pi installation, or select an available model for each agent.

## 1. Start a project

Install Baton as described in the [README](../Readme.md). Choose a **trusted Git repository** and run:

```sh
baton /path/to/project
```

On first launch, Baton initializes an empty configuration in `.baton/` automatically. Open <http://127.0.0.1:5173> for the UI. Baton does not automatically create the example pipeline or download skills. Set `BATON_PORT` if needed.

Install Pi on the machine running Baton and sign in directly in Pi. Pi loads `AGENTS.md` from the project automatically; put further required instructions in the agent prompt, pipeline prompt or an assigned skill. See [runtime orchestration](orchestration.md).

### Shortcut: copy the example

Instead of steps 2–4, you can copy the example configuration into a project without existing agents, pipelines or skills. Start Baton once so that it generates `.baton/project.yml`, stop it, then run this from your project, with `/path/to/baton` pointing to a checkout of this repository:

```sh
mkdir -p .agents/skills
cp -R /path/to/baton/examples/demo/.baton/agents /path/to/baton/examples/demo/.baton/pipelines .baton/
cp -R /path/to/baton/examples/demo/.agents/skills/. .agents/skills/
baton run pipelines
```

Do not copy the example's `project.yml`: its `projectId` identifies local session storage and must be unique per project. Review the copied instructions, adapt them to your project, then start Baton again and continue with [step 5](#5-run-a-task).

## 2. Import skills

In **Skills → Import skill**, paste each GitHub folder URL and import it. These URLs pin the reviewed source to a specific commit:
- [`concise-planning`](https://github.com/sickn33/agentic-awesome-skills/tree/b4bd5a153dd1e0a66789b6c971f731cdcf492a46/skills/concise-planning)
- [`code-review-excellence`](https://github.com/sickn33/agentic-awesome-skills/tree/b4bd5a153dd1e0a66789b6c971f731cdcf492a46/skills/code-review-excellence)
- [`verification-before-completion`](https://github.com/obra/superpowers/tree/2ce8aa15d05bd57213e6f746f953aafb7ded7a8b/skills/verification-before-completion)

The example also assigns `ponytail`, already included at [`examples/demo/.agents/skills/ponytail/SKILL.md`](../examples/demo/.agents/skills/ponytail/SKILL.md). You may copy that skill directory into your project's `.agents/skills/` or omit it from the builder.

Review third-party instructions before using them. Skills are instructions, not permissions or a sandbox. Importing a folder also downloads supporting files, but only the `SKILL.md` body is automatically added to the agent context. See [project skills](skills.md).

## 3. Create agents

In **Agents → Create agent**, create these agents. For each one, select Pi CLI and keep Pi's default model or choose another available model. Copy the corresponding agent text from the [example agents](../examples/demo/.baton/agents/), adapting it to your project. Instructions define reusable agent behavior; each agent pipeline step can add its own task-specific prompt. Assign the skills below:

| Agent ID            | Responsibility                                     | Skills                                                     |
| ------------------- | -------------------------------------------------- | ---------------------------------------------------------- |
| `factory-planner`   | Inspect the task and provide a focused plan        | `concise-planning`                                         |
| `factory-builder`   | Implement changes and run relevant checks          | `verification-before-completion`; optionally `ponytail`    |
| `factory-reviewer`  | Independently review the worktree changes          | `code-review-excellence`, `verification-before-completion` |
| `factory-committer` | Create a scoped Conventional Commit after approval | `verification-before-completion`                           |

The builder discovers project checks and reports the commands and results. This is agent-driven, not a deterministic test gate; a reviewer should verify important claims.

## 4. Build the pipeline

In **Pipelines → Create pipeline**, add the steps in this order, then configure their transitions. The first step is the entry point; `End` below means a transition with no destination.

| Step ID    | Agent or human      | Transitions |
| ---------- | ------------------- | ----------- |
| `plan`     | `factory-planner`   | `completed` → `build`; `blocked` → `help` |
| `build`    | `factory-builder`   | `completed` → `review`; unfinished work stays in its Ralph loop |
| `review`   | `factory-reviewer`  | `completed` → `approval`; `revise` → `build`; `blocked` → `help` |
| `approval` | Human               | `approved` → `commit`; `responded` → `build`; `rejected` → End |
| `commit`   | `factory-committer` | `completed` → End; `blocked` → `help` |
| `help`     | Human               | `responded` → `plan`; `rejected` → End |

Compare your configuration with the `software-factory` pipeline in the [example](../examples/demo/.baton/pipelines/software-factory.yml). Every Pi agent step must call the automatically injected `report_outcome` tool; the example prompts instruct agents to do so. A blocked planner reports its uncertainty in its handoff and routes to human help.

**Review loops have no automatic cost limit.** The global attempt limit bounds visits, and repeated identical unresolved findings can pause the run for human input; neither mechanism detects every unproductive loop. Monitor the run and cancel it if needed. Human approval does not merge or push the branch. A final human `rejected` transition ends the run as failed. See [workflow transitions](workflow-transitions.md) and the [user guide](user-guide.md).

## 5. Run a task

In **Tasks**, create a task with a clear description and acceptance criteria, select the pipeline, save it and start a run. Inspect step outputs and test results under **Runs**. When the run waits for a human, review the changes and approve, reject, or send a response as appropriate. The commit agent runs only after approval.

Each task has its own persistent Git worktree. A worktree is **not a sandbox**: shell commands can affect resources outside it. Use a container, VM or dedicated OS user for stronger isolation. Task completion or deletion removes its worktree and discards any uncommitted changes; review and preserve anything needed first. See [tasks](tasks.md).
