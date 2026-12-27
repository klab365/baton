# Pipeline execution: steps, transitions, and agent loops

A pipeline is an ordered graph. Baton starts at the first step and runs one step at a time. Agent, shell, and human steps have different execution behavior; transitions determine what happens after a step completes.

## Overview

```mermaid
flowchart TD
    S([Run starts]) --> A{Current step type?}
    A -->|agent| I[Invoke configured agent]
    I --> R[Agent calls report_outcome]
    R -->|loop_complete: false| C[Feed prior result back to same agent step]
    C --> I
    R -->|loop_complete: true| V[Validate handoff and outcome]
    A -->|shell| H[Run configured command]
    A -->|human| W[Pause and wait for a response]
    V --> T{Exact matching transition}
    H --> T
    W --> T
    T -->|to: step ID| N[Start destination step]
    N --> A
    T -->|to: null| E([Run ends])
```

The loop inside an agent step and transitions between steps are separate mechanisms. An agent loop repeats the same step and the same attempt; a transition finishes that step and routes the run to another step, possibly one that was already visited.

## Agent-step loop

The pipeline engine invokes the runtime's `run_turn` contract once per iteration and receives the output, report status, and optional usage together. Baton, not the adapter, owns the Ralph loop and pipeline transitions.

Every Pi pipeline agent step receives Baton’s automatically injected `report_outcome` control tool, separate from the agent's configurable work tools, and runs as a bounded Ralph loop:

1. Baton invokes the configured agent with the step context and task instructions.
2. The agent must call `report_outcome`, including a structured handoff and an explicit `loop_complete` boolean.
3. `loop_complete` refers to the agent's own work in this step, not to the whole task. With `outcome: completed` and `loop_complete: false`, Baton ignores that call's pipeline outcome, includes the previous result in the next prompt, and invokes the same agent step again.
4. With `loop_complete: true`, or with any outcome other than `completed`, Baton validates the handoff and outcome, then evaluates the step's transitions.
5. If the agent never reports completion before the limit, Baton fails the step. Missing or invalid reports use the bounded report-repair path.

Example tool arguments:

```json
{
  "loop_complete": false,
  "outcome": "completed",
  "summary": "The implementation is in place; I still need to add and run regression tests.",
  "structured_handoff": {
    "version": 1,
    "summary": "Implementation done; regression coverage remains.",
    "nextAction": "Add the regression test and run it."
  }
}
```

On an intermediate call, `outcome` is required and must be allowed by the step, but it does not route the pipeline. Only the final call (`loop_complete: true` or an outcome other than `completed`) selects the transition. The agent's `summary` and structured handoff describe progress; Baton feeds the previous runtime result into the next iteration.

The default per-agent loop limit is 100. A step's `maxAttempts` overrides that loop limit and also caps visits to that step. The pipeline-level `maxAttempts` is a separate run-wide cap on started step visits (default 50); inner Ralph iterations do not create additional step attempts or consume that global visit count. Shell and human steps do not have agent loops.

Pi's Baton status shows `Ralph loop N/LIMIT` while an iteration is running. The same iteration marker is recorded in the run trace. `attempt` is the pipeline step visit number, not the loop iteration number.

## Transitions

A transition is an exact outcome-to-destination mapping:

```yaml
- id: build
  name: Implement
  type: agent
  agentId: builder
  maxAttempts: 8
  transitions:
  - outcome: completed
    to: verify

- id: review
  name: Review
  type: agent
  agentId: reviewer
  transitions:
  - outcome: completed
    to: publish
  - outcome: revise
    to: build
```

After an agent's final `report_outcome`, Baton selects the edge whose `outcome` exactly matches the report. `to` names an existing step, or `null` ends the run. Each agent step can report only outcomes configured for that step. The reviewer's generic `revise` route returns to build; the builder handles its own unfinished work inside its Ralph loop before reporting `completed`.

Every step must have at least one explicit transition. A transition with `to: null` explicitly ends the run. A configured terminal outcome generally succeeds, while `failed` and `blocked` end in failure. Baton rejects missing/empty transition lists when loading new project configuration; historical snapshots receive compatibility transitions when read.

## Other step types

- **Shell:** runs its configured command and routes based on its exit result. It does not call an agent or enter a Ralph loop.
- **Human:** pauses the run. An approval uses `approved`, a written response uses `responded`, and rejection uses `rejected`; each must have an explicit configured transition.

## Reading a run

Use the run's step list and trace together:

- `stepId` and `attempt` identify the pipeline visit.
- `ralphIteration` trace entries show the inner iteration, for example `Ralph loop 4/100`.
- `report_outcome`'s final outcome explains which transition was selected.
- A repeated `stepId` with a higher `attempt` means the graph routed back to that step, starting a new visit; it is different from an increased Ralph iteration number.

See [Pipelines](pipelines.md) for configuration and [Directed workflows and human decisions](workflow-transitions.md) for transition and handoff details.
