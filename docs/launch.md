# Launch texts

Wording for the README, website and announcements, from [#286](https://github.com/klab365/baton/issues/286). Nothing here is published automatically.

- **Category:** Software Factory Runtime
- **Idea:** Software Factories as Code
- **Audience:** developers and teams who use coding agents and do not want to explain checks, reviews and approvals again for every task

## Hero

> # Baton — Software Factories as Code
>
> Define your development process in YAML. Baton runs it with AI agents, automated checks, and human decisions — from issue to pull request.

Calls to action: [Run your first factory](getting-started.md) · [Explore the YAML](../examples/launch-demo/.baton/pipelines/launch-demo.yml)

## Short pitch

> Your coding agent knows how to write code. How does it know when your team is ready to ship? Baton is a Software Factory Runtime. Put your workflow in the repository: who builds, what gets tested, who reviews, and when a human steps in. Change the process with a pull request.

## German

> **Euer Entwicklungsprozess gehört ins Repository.**
>
> Mit Baton beschreibt ihr in YAML, wie aus einer Aufgabe ein Pull Request wird. Agenten schreiben Code, eure Checks prüfen ihn, und ihr legt fest, wann ein Mensch entscheidet.

## Landing page messages

Each message names the behavior that supports it.

| Message | Supported by |
| --- | --- |
| **Review the workflow like code.** Version agent instructions and pipeline changes alongside your project. | Agents and pipelines are YAML files in [`.baton/`](project-configuration.md). |
| **A failed check is a route, not a dead end.** Send the result back to the builder or pause for a human decision. | Shell steps route on `completed` and `failed`; see [transitions](workflow-transitions.md). |
| **Pass the baton, not the entire conversation.** Choose which steps see the original task and what gets handed over. | `includeTask` and structured handoffs; see [step context](workflow-transitions.md#managed-runtime-step-context). |

## Launch post

> We kept telling coding agents the same thing: run the checks, ask for review, stop if you’re blocked. So we put that process in the repo. Meet Baton, a Software Factory Runtime for workflows defined in YAML.

## 60-second demo

Record a real run of the [launch demo](../examples/launch-demo/). Cut waiting time if needed, but do not stage results.

| Time | Picture | Point |
| --- | --- | --- |
| 0–10 s | The task next to `launch-demo.yml` | The process is a file in the repository. |
| 10–22 s | `check` fails; highlight `failed` → `build` in the YAML | A failed check is a route. |
| 22–40 s | The builder fixes `slugify.sh`, `check` passes, `review` starts | The review uses a separate agent. |
| 40–55 s | A person approves; the resulting commit, or the pull request if you added a publishing step | A human decides. |
| 55–60 s | **Change the workflow with a pull request.** | |

The demo pipeline ends with a local commit. To show a pull request, use a repository you may publish to, and change the `commit` step's prompt and its agent's instructions so that they push the branch and open one.

## Limits to respect

- Baton does not read issues or open pull requests by itself. The issue text goes into the task, and a configured agent publishes.
- Do not promise time savings or quality gains without measurements.
- Do not describe worktrees as a sandbox or as isolation for shell commands.
- "Independent review" means a separate agent with its own instructions, not a guarantee of correctness.
- The handoff message has limits: a reused agent session can contain earlier conversation, and the original task accompanies recorded human responses even without `includeTask`.

## Before publishing

- [ ] Record the demo and check it for private paths, names and credentials.
- [ ] Update the GitHub repository description, which still uses the earlier wording.
- [ ] Recheck the getting-started link when guided setup ([#284](https://github.com/klab365/baton/issues/284)) or the documentation website ([#108](https://github.com/klab365/baton/issues/108)) is available.
