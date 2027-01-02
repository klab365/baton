# Launch demo

A small project whose checks fail. The [pipeline](.baton/pipelines/launch-demo.yml) sends the failure to a builder, runs the checks again, asks a second agent for a review and waits for your approval before it creates a local commit. Nothing is pushed.

```text
check ──failed──▶ build ──▶ check ──completed──▶ review ──▶ approval ──▶ commit
```

`slugify.sh` contains the bug, and `check.sh` is the check. Both need only a POSIX shell.

## Run it

You need Baton, Git with a configured identity, and Pi signed in with a default model. Agent steps call that model and may cost money. They run commands with your permissions; a worktree is not a sandbox.

1. Copy the scripts into an empty directory and start Baton there. It creates a Git repository and `.baton/project.yml`. Stop it with Ctrl-C once it prints the address.

   ```sh
   source=/path/to/baton/examples/launch-demo
   mkdir slug-demo && cd slug-demo
   cp "$source"/*.sh .
   baton
   ```

2. Add the agents and the pipeline, commit everything and start Baton again. The commit matters: task worktrees start from `HEAD`.

   ```sh
   cp -R "$source/.baton/agents" "$source/.baton/pipelines" .baton/
   git add . && git commit -m "chore: set up the demo"
   baton
   ```

3. Open the printed address. Under **Tasks**, create a task with the `launch-demo` pipeline and start it:

   > Make `sh ./check.sh` pass by fixing `slugify.sh`. Do not edit `check.sh`.

4. Follow the run under **Runs**. When it waits at **Human approval**, review the diff in the task worktree, then approve, respond or reject.

## Actual check output

The first check fails with the scripts in this directory:

```text
ok: 'Release Notes' -> 'release-notes'
FAILED: 'Hello,  World!' -> expected 'hello-world', got 'hello,--world!'
FAILED: '  Ready to ship?  ' -> expected 'ready-to-ship', got '--ready-to-ship?--'
```

The check is deterministic; the agents are not. A builder can need several attempts, and the run stops after 12 step visits.

See the [60-second storyboard](../../docs/launch.md#60-second-demo) for a recording.
