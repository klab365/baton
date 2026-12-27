# Runtime authentication and local sessions

Coding-agent runtimes manage their own provider authentication. Sign in directly in Pi on the machine running Baton, under the same user account. Baton's agent editor lists models reported by `pi --list-models`; choose a model there only to override Pi's configured default.

Baton stores managed Pi sessions under the project-specific directory rooted at `~/.local/share/baton/credentials/projects/<project-id>` by default. `BATON_CREDENTIAL_DIR` overrides the base directory. The path contains run and agent sessions, not Pi's provider authentication. Clones with the same project ID share the directory; only one Baton process may use that ID at a time.

Protect session directories and treat run data as sensitive. Never put secrets into prompts, project configuration, run records, or logs. A Git worktree is not a sandbox; agents and their tools run with the permissions of the Baton process. See [runtime orchestration](orchestration.md).
