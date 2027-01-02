# Baton — Software Factories as Code

Define your development process in YAML. Baton runs it with AI agents, automated checks, and human decisions — from issue to pull request.

**[Run your first factory](docs/getting-started.md)** · **[Explore the YAML](examples/launch-demo/.baton/pipelines/launch-demo.yml)**

Your coding agent knows how to write code. How does it know when your team is ready to ship? Baton is a Software Factory Runtime. Put your workflow in the repository: who builds, what gets tested, who reviews, and when a human steps in. Change the process with a pull request.

This step from the [launch demo](examples/launch-demo/) runs a check. If it passes, an independent review starts; if it fails, the output goes back to the builder:

```yaml
- id: check
  name: Run the checks
  type: shell
  command: sh ./check.sh
  timeoutSeconds: 60
  transitions:
  - outcome: completed
    to: review
  - outcome: failed
    to: build
```

- **Review the workflow like code.** Version agent instructions and pipeline changes alongside your project.
- **A failed check is a route, not a dead end.** Send the result back to the builder or pause for a human decision.
- **Pass the baton, not the entire conversation.** Choose which steps see the original task and what gets handed over.

![Example workflow: plan, build, review and human decision](docs/assets/software-factory.gif)

_An example workflow; pipeline steps and transitions are configurable._

Baton runs locally as a Rust API and CLI with a SvelteKit interface. It controls the workflow; the Pi CLI executes the agent steps. Baton does not fetch issues, commit, push or open pull requests by itself: you put the issue text in the task, and a pipeline publishes only if you configure an agent to do so.

## Install the CLI

On macOS or glibc-based Linux (x86-64 or ARM64), install the latest GitHub Release:

```sh
curl -fsSL https://raw.githubusercontent.com/klab365/baton/main/install.sh | sh
```

The script installs `baton` to `~/.local/bin`; make sure that directory is on your `PATH`. Set `BATON_INSTALL_DIR` to change the destination or `BATON_VERSION` to select a release, for example:

```sh
curl -fsSL https://raw.githubusercontent.com/klab365/baton/main/install.sh | BATON_VERSION=0.1.0 sh
```

You can instead download an archive from [GitHub Releases](https://github.com/klab365/baton/releases) and manage the binary with your preferred tooling, including mise. Linux builds target glibc, not musl. The release binary includes the API and web UI; Node and Bun are not required at runtime.

## Get started

In a Git project, start the installed API:

```sh
cd /path/to/project
baton
```

On first launch Baton creates `.baton/` and initializes an empty project configuration automatically, without a prompt. If the directory is not in a Git repository, Baton also runs `git init` and commits `.baton/project.yml` and `.baton/.gitignore`; this requires a configured Git identity. See [which files to commit](docs/user-guide.md#files-configuration-and-security).

Open <http://127.0.0.1:5173> for the embedded UI. The CLI always binds to `127.0.0.1`; external binding is not supported. Baton has no authentication and must not be exposed through a reverse proxy. `BATON_PORT` changes the starting port. If it is occupied, Baton uses the next available port and prints the address. For managed model execution, sign in directly in Pi, then configure agents, create a pipeline, and start a task. Follow the [Software Factory getting started guide](docs/getting-started.md) for a complete example. The `fake` runtime is available for offline testing. Agent execution requires Git; managed model execution also requires the Pi CLI on Baton's PATH.

A worktree is **not a sandbox**: agents may run commands with the permissions of the Baton process. Use a container, VM or dedicated OS user for stronger isolation. Task prompts and run data are local and can be sensitive.

Pipeline shell steps run their configured `sh -c` command in the task worktree, with the Baton process's permissions (not in a sandbox). They stop on cancellation and time out after 300 seconds by default; set `timeoutSeconds` per shell step (1–86400 seconds) to change the limit. Exit code 0 produces `completed`; all other exit statuses and timeouts produce `failed`. Configure transitions for those outcomes to route results; without a matching route, failures stop the run. The exit status and bounded stdout/stderr are passed to later steps. Baton does not commit their changes.

Agents can be configured with an explicit allowed tool list in the Agents UI. An omitted list preserves the default tools; an empty list disables all agent work tools. Baton automatically injects the required `report_outcome` control tool into every Pi agent execution; it is not configurable. Disabling `write` and `edit` does not prevent changes if `shell` is enabled: shell commands can modify files and access resources outside the worktree.

## Set up with a coding agent

Copy this prompt into your coding agent from the Git repository where you want to use Baton:

```text
Help me set up Baton for this repository. First inspect the repository, Git status,
project instructions, and existing Baton configuration and skills without changing files
or accessing the network. Then interview me about the project and its users, technology
stack, preferred workflow, and capabilities I want agents to provide. Adapt your questions
to what the repository already tells you.

Baton's documentation is at https://github.com/klab365/baton. After I approve network
access, read docs/project-configuration.md, docs/pipelines.md and examples/demo/ before
proposing any configuration. The goal is a working .baton/ directory with agents and one
pipeline. Do not write .baton/project.yml yourself or copy it from another project; if it
is missing, ask me to start `baton` once so that it is generated.

Summarize what you learned and recommend a
minimal setup and only skills that fit my answers and this repository; explain each skill's
value and name its source and revision. Prefer existing skills. Ask for my explicit approval
before any network access, and separately before installing each third-party skill. After
I approve fetching a skill, inspect its source and contents and explain any concerns; do not
install untrusted skills. Install and assign a skill only after I explicitly approve it, and
never overwrite existing configuration, skills, or assignments. Ask before installing
software, changing project files, starting tasks, or running agents. When finished, verify
the configuration with `baton run pipelines`. Report what changed,
checks and results, failures, and any manual steps. Do not ask me to paste secrets into this
conversation.
```


## Development

```sh
mise install
(cd packages/baton-web && bun install --frozen-lockfile)
mise run dev
```

This starts the API and Vite development UI using the repository root as the project. Set `BATON_PROJECT_DIR` to use another project, for example `BATON_PROJECT_DIR=examples/demo mise run dev`. The API is on port 5173 and Vite on port 5174, proxying `/api` to the backend. The development proxy validates local Host and browser Origin headers before forwarding API requests, including mutations. It is intended only for local development and must not be exposed remotely. To build a standalone binary from source, run `(cd packages/baton-web && bun run build)` followed by `BATON_WEB_DIR="$PWD/packages/baton-web/build" cargo build --release -p baton-cli`. Without `BATON_WEB_DIR`, Rust builds show a placeholder instead of the embedded UI. To run checks:

```sh
mise run check-format
mise run lint
mise run check
mise run test
mise run test-embedded-web
mise run build
```

## Documentation

Start with the [documentation overview](docs/README.md), or go directly to a topic:

- [User guide](docs/user-guide.md) — features, workflows, CLI and troubleshooting
- [Getting started: build a Software Factory](docs/getting-started.md) and the [example project](examples/demo/)
- [Launch demo](examples/launch-demo/) — a failing check, a fix, a review and a human approval
- [Architecture and request lifecycle](docs/architecture.md)
- [Project configuration](docs/project-configuration.md)
- [Pipelines](docs/pipelines.md) and [workflow transitions](docs/workflow-transitions.md)
- [Tasks](docs/tasks.md) and [runtime orchestration](docs/orchestration.md)
- [Work in an existing Pi, Claude Code or Codex session](docs/session-work.md) — stepwise `baton run` commands (`baton work` compatibility alias)
- [Skills](docs/skills.md) and [runtime authentication](docs/local-provider-storage.md)
- [Release process](docs/releases.md)

Baton currently runs agents locally; remote execution targets are not implemented.

## Browser tests

Install dependencies with `mise install`, then install Chromium with `cd packages/baton-web && bunx playwright install chromium`. From the repository root run `mise run test-browser`. The tests use mocked API responses and do not require a running backend. CI installs Chromium and uses the GitHub-hosted runner's system dependencies before running them.
