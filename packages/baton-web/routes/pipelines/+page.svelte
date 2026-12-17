<script lang="ts">
import { invalidateAll } from "$app/navigation";
import ArrowDown from "@lucide/svelte/icons/arrow-down";
import ArrowUp from "@lucide/svelte/icons/arrow-up";
import Box from "@lucide/svelte/icons/box";
import ChevronRight from "@lucide/svelte/icons/chevron-right";
import Cpu from "@lucide/svelte/icons/cpu";
import GripVertical from "@lucide/svelte/icons/grip-vertical";
import Plus from "@lucide/svelte/icons/plus";
import Trash2 from "@lucide/svelte/icons/trash-2";
import Button from "../../components/Button.svelte";
import ConfirmationDialog from "../../components/ConfirmationDialog.svelte";
import EmptyState from "../../components/EmptyState.svelte";
import Field from "../../components/Field.svelte";
import PageHeader from "../../components/PageHeader.svelte";
import MultilineInput from "../../components/MultilineInput.svelte";
import ResourceSelect from "../../components/ResourceSelect.svelte";
import type { Agent } from "../../lib/generated/Agent";
import type { Pipeline } from "../../lib/generated/Pipeline";
import type { Outcome } from "../../lib/generated/Outcome";
const outcomes: Outcome[] = [
	"completed",
	"approved",
	"responded",
	"revise",
	"blocked",
	"failed",
	"rejected",
];
type PipelineConfiguration = {
	revision: string;
	pipelines: Pipeline[];
	agents: Agent[];
};
let { data } = $props();
let draft = $state<Pipeline | null>(null);
let revision = $state("");
let editing = $state(false);
let error = $state("");
let busy = $state(false);
let message = $state("");
let deleting = $state(false);
let expandedStepIds = $state<Set<string>>(new Set());
const config = $derived(data.configuration as PipelineConfiguration | null);
function open(pipeline?: Pipeline) {
	if (!config) return;
	draft = pipeline
		? {
				...structuredClone(pipeline),
				steps: pipeline.steps.map((step) => {
					const transitions =
						step.type === "human"
							? step.transitions.map((transition) => ({
									...transition,
									outcome:
										transition.outcome === "completed"
											? "responded"
											: transition.outcome === "failed"
												? "rejected"
												: transition.outcome,
								}))
							: step.transitions;
					return step.type === "agent"
						? { ...step, prompt: step.prompt ?? "", transitions }
						: { ...step, transitions };
				}),
			}
		: { id: "", maxAttempts: 50, steps: [] };
	expandedStepIds = new Set();
	revision = config.revision;
	editing = Boolean(pipeline);
	error = "";
	message = "";
}
function add() {
	if (!config) return;
	const id = crypto.randomUUID();
	draft?.steps.push({
		id,
		name: "",
		type: "agent",
		agentId: config.agents[0]?.id ?? "",
		prompt: "",
		transitions: [],
	});
	expandedStepIds = new Set([...expandedStepIds, id]);
}
function setStepType(index: number, value: string) {
	if (!draft || !config) return;
	const { id, name } = draft.steps[index];
	const common = {
		id,
		name,
		maxAttempts: draft.steps[index].maxAttempts,
		transitions: [],
	};
	if (value === "human") draft.steps[index] = { ...common, type: "human" };
	else if (value === "shell")
		draft.steps[index] = { ...common, type: "shell", command: "" };
	else
		draft.steps[index] = {
			...common,
			type: "agent",
			agentId: config.agents[0]?.id ?? "",
			prompt: "",
		};
}
function toggleStep(id: string) {
	const next = new Set(expandedStepIds);
	next.has(id) ? next.delete(id) : next.add(id);
	expandedStepIds = next;
}
function move(index: number, delta: number) {
	if (!draft) return;
	const steps = [...draft.steps];
	[steps[index], steps[index + delta]] = [steps[index + delta], steps[index]];
	draft.steps = steps;
}
async function save(remove = false) {
	if (!draft) return;
	busy = true;
	error = "";
	message = "";
	try {
		const response = await fetch(
			`/api/pipelines${editing ? `/${encodeURIComponent(draft.id)}` : ""}`,
			{
				method: remove ? "DELETE" : editing ? "PUT" : "POST",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify({
					revision,
					...(remove ? {} : { pipeline: draft }),
				}),
			},
		);
		if (!response.ok) {
			const body = await response.json();
			throw new Error(body.error ?? "Could not save pipeline.");
		}
		draft = null;
		deleting = false;
		await invalidateAll();
		message = remove ? "Pipeline deleted." : "Pipeline saved.";
	} catch (cause) {
		error = cause instanceof Error ? cause.message : "Could not save pipeline.";
	} finally {
		busy = false;
	}
}
</script>

<svelte:head><title>Pipelines · Baton</title></svelte:head>
<PageHeader title="Pipelines" description="Configure sequential handoffs, bounded review loops, and human decisions.">
 {#snippet actions()}<Button disabled={!config || busy} onclick={() => open()}> <Plus size={17} /> Create pipeline</Button>{/snippet}
</PageHeader>
{#if error}<p role="alert" class="status status-error">{error}</p>{/if}
{#if message}<p role="status" class="status status-success">{message}</p>{/if}
{#if !config}
 <EmptyState title="Configuration unavailable" description="Initialize or repair project configuration in Settings before editing pipelines." />
{:else}
 <div class="pipeline-workbench">
  <aside class="pipeline-sidebar" aria-label="Pipeline library">
   <div class="sidebar-heading"><div><span class="eyebrow">Library</span><h2>Your pipelines</h2></div><span class="count">{config.pipelines.length}</span></div>
   <p class="muted">Pipelines combine agents, shell commands, and human decisions.</p>
   {#if !config.agents.length}
    <div class="agent-warning"><Cpu size={18} /><div><strong>No agents available</strong><span>Create an agent to use agent steps, or use shell and human steps.</span></div></div>
   {/if}
   <div class="pipeline-list">
   {#each config.pipelines as pipeline (pipeline.id)}
    <button class:selected={draft?.id === pipeline.id} class="pipeline-item" onclick={() => open(pipeline)}><span class="pipeline-item-icon"><Box size={18} /></span><span><strong>{pipeline.id}</strong><small>{pipeline.steps.length} {pipeline.steps.length === 1 ? "step" : "steps"}</small></span><ChevronRight size={17} /></button>
   {:else}<div class="empty-library"><Box size={24} /><strong>No pipelines yet</strong><span>Create your first ordered agent handoff.</span></div>{/each}
   </div>
  </aside>
  <section class="editor" aria-label="Pipeline editor">
   {#if !draft}
    <div class="editor-placeholder"><div class="placeholder-icon"><Box size={28} /></div><h2>Select a pipeline to edit</h2><p>Choose a pipeline from the library, or create a new one.</p></div>
   {:else}
    <form onsubmit={(event) => { event.preventDefault(); save(); }}>
     <div class="editor-toolbar"><div class="editor-title-fields"><span class="eyebrow">{editing ? "Editing pipeline" : "New pipeline"}</span><Field label="Pipeline ID" for="pipeline-name" required>{#snippet children({ describedBy })}<input id="pipeline-name" value={draft?.id ?? ""} oninput={(event) => { if (draft) draft.id = event.currentTarget.value; }} required aria-describedby={describedBy} disabled={busy || editing} placeholder="e.g. product-delivery" />{/snippet}</Field></div><div class="toolbar-actions"><Button variant="secondary" disabled={busy} onclick={() => { draft = null; error = ""; }}>Cancel</Button><Button type="submit" loading={busy} disabled={!draft.steps.length || draft.steps.some((step) => step.transitions.length === 0)}>Save changes</Button></div></div>
     <Field label="Maximum pipeline attempts" for="pipeline-max-attempts" hint="Default 50. Counts every started agent, shell, and human visit; failed and interrupted visits count.">{#snippet children({ describedBy })}<input id="pipeline-max-attempts" type="number" min="1" max="1000" step="1" value={draft?.maxAttempts ?? 50} oninput={(event) => { if (draft) draft.maxAttempts = Number(event.currentTarget.value); }} aria-describedby={describedBy} disabled={busy} required />{/snippet}</Field>
     <ol class="step-flow" aria-label="Ordered pipeline steps">
      {#each draft.steps as step, index (step.id)}
       <li class="step-node">
        <div class="flow-line" aria-hidden="true">{#if index > 0}<ArrowDown size={18} />{/if}</div>
        <article class="step-card">
         <header class="step-header"><div class="step-number">{index + 1}</div><button type="button" class="step-title" aria-expanded={expandedStepIds.has(step.id)} aria-controls={`step-details-${step.id}`} onclick={() => toggleStep(step.id)}><strong>{step.name || "Untitled step"}</strong></button><div class="step-controls"><button type="button" class="icon-button" aria-label={`Move ${step.name || `step ${index + 1}`} up`} disabled={busy || index === 0} onclick={() => move(index, -1)}><ArrowUp size={17} /></button><button type="button" class="icon-button" aria-label={`Move ${step.name || `step ${index + 1}`} down`} disabled={busy || index === draft.steps.length - 1} onclick={() => move(index, 1)}><ArrowDown size={17} /></button><button type="button" class="icon-button remove-step" aria-label={`Remove ${step.name || `step ${index + 1}`}`} disabled={busy} onclick={() => { if (draft) draft.steps = draft.steps.filter((item) => item.id !== step.id); }}><Trash2 size={16} /></button><GripVertical class="drag-hint" size={19} aria-hidden="true" /></div></header>
         <ul class="route-overview" aria-label={`Routes from ${step.name || `step ${index + 1}`}`}>
          {#each step.transitions as transition}
           <li><span class="route-outcome">{transition.outcome}</span><span class="route-destination">Next: {transition.to === null ? "End run" : draft.steps.find((target) => target.id === transition.to)?.name || transition.to}</span></li>
          {:else}<li class="no-routes">No routes configured</li>{/each}
         </ul>
         {#if expandedStepIds.has(step.id)}<div class="step-body" id={`step-details-${step.id}`}>
          <div class="step-full-width"><Field label="Step name" for={`name-${step.id}`} required>{#snippet children()}<input id={`name-${step.id}`} bind:value={step.name} required disabled={busy} placeholder="e.g. Research request" />{/snippet}</Field></div>
          <Field label="Step type" for={`type-${step.id}`}>{#snippet children()}<ResourceSelect id={`type-${step.id}`} value={step.type} items={[{ id: "agent", name: "Agent" }, { id: "human", name: "Human wait" }, { id: "shell", name: "Shell" }]} placeholder="Select a step type" label="Step types" disabled={busy} onValueChange={(value) => setStepType(index, value)} />{/snippet}</Field>
          {#if step.type === "shell"}<Field label="Command" for={`command-${step.id}`} required>{#snippet children({ describedBy })}<input id={`command-${step.id}`} bind:value={step.command} required aria-describedby={describedBy} disabled={busy} />{/snippet}</Field>{/if}
          {#if step.type === "agent"}<Field label="Agent" for={`agent-${step.id}`} required>{#snippet children({ describedBy, invalid })}<ResourceSelect id={`agent-${step.id}`} bind:value={step.agentId} items={config.agents} placeholder="Select an agent" kind="agent" {describedBy} {invalid} disabled={busy} />{/snippet}</Field>{/if}
          <Field label="Maximum attempts" for={`max-attempts-${step.id}`} hint="Optional per-run limit for this step; failed and interrupted attempts count.">{#snippet children({ describedBy })}<input id={`max-attempts-${step.id}`} type="number" min="1" step="1" value={step.maxAttempts ?? ""} oninput={(event) => { const value = event.currentTarget.value; step.maxAttempts = value === "" ? undefined : Number(value); }} aria-describedby={describedBy} disabled={busy} />{/snippet}</Field>
          {#if step.type === "shell"}<Field label="Timeout in seconds" for={`timeout-${step.id}`}>{#snippet children({ describedBy })}<input id={`timeout-${step.id}`} type="number" min="1" max="86400" placeholder="300" bind:value={step.timeoutSeconds} aria-describedby={describedBy} disabled={busy} />{/snippet}</Field>{/if}
          {#if step.type === "agent"}<Field label="Original task" for={`include-task-${step.id}`} hint="Controls newly supplied context; an existing agent session may retain earlier information.">{#snippet children({ describedBy, invalid })}<ResourceSelect id={`include-task-${step.id}`} value={step.includeTask === true ? "include" : "omit"} items={[{ id: "include", name: "Include original task" }, { id: "omit", name: "Omit original task" }]} label="Original task context" placeholder="Select task context" {describedBy} {invalid} disabled={busy} onValueChange={(value) => step.includeTask = value === "include"} />{/snippet}</Field>{/if}
          {#if step.type === "agent"}<div class="step-full-width"><Field label="Step prompt" for={`prompt-${step.id}`} hint="Instructions for this step, in addition to the agent’s instructions, task, and handoff.">{#snippet children({ describedBy })}<MultilineInput id={`prompt-${step.id}`} bind:value={step.prompt} rows={4} disabled={busy} {describedBy} placeholder="What should the agent do in this step?" />{/snippet}</Field></div>{/if}
          <section class="transition-editor" aria-labelledby={`routing-${step.id}`}>
            <header class="transition-heading"><div><span class="eyebrow">Routing</span><h3 id={`routing-${step.id}`}>What happens next?</h3><p>Define explicit outcomes and destinations for every step.</p></div></header>
            {#if step.transitions.length}
              <ol class="transition-list" aria-label="Explicit transitions">
              {#each step.transitions as transition, routeIndex}
                <li class="transition-card">
                  <span class="route-number">Route {routeIndex + 1}</span>
                  <Field label="When the outcome is" for={`outcome-${step.id}-${routeIndex}`}>{#snippet children({ describedBy, invalid })}<ResourceSelect id={`outcome-${step.id}-${routeIndex}`} bind:value={transition.outcome} items={outcomes.filter((outcome) => step.type === "human" ? ["approved", "responded", "rejected"].includes(outcome) : step.type === "shell" ? ["completed", "failed"].includes(outcome) : ["completed", "blocked", "failed", "revise"].includes(outcome)).map((outcome) => ({ id: outcome, name: outcome.replaceAll("_", " ") }))} placeholder="Select an outcome" label="Outcomes" {describedBy} {invalid} disabled={busy} />{/snippet}</Field>
                  <div class="route-arrow" aria-hidden="true">→</div>
                  <Field label="Send the task to" for={`target-${step.id}-${routeIndex}`}>{#snippet children({ describedBy, invalid })}<ResourceSelect id={`target-${step.id}-${routeIndex}`} value={transition.to ?? "__end__"} items={[{ id: "__end__", name: "End run" }, ...(draft?.steps ?? []).map((target) => ({ id: target.id, name: target.name || target.id }))]} placeholder="Select a destination" label="Destinations" {describedBy} {invalid} disabled={busy} onValueChange={(value) => transition.to = value === "__end__" ? null : value} />{/snippet}</Field>
                  <button class="remove-route" type="button" aria-label={`Remove route ${routeIndex + 1}`} disabled={busy} onclick={() => { step.transitions = step.transitions.filter((_, i) => i !== routeIndex); }}><Trash2 size={15} /></button>
                </li>
              {/each}
              </ol>
            {:else}
              <div class="sequential-route"><span>Missing routes</span><strong>Add an explicit route before saving.</strong></div>
            {/if}
            <Button variant="secondary" disabled={busy} onclick={() => { step.transitions.push({ outcome: step.type === "human" ? "approved" : "completed", to: null }); }}>Add conditional route</Button>
          </section>
         </div>{/if}
        </article>
       </li>
      {/each}
     </ol>
     {#if !draft.steps.length}<div class="empty-flow"><p>Add at least one step before saving.</p></div>{/if}
     <button type="button" class="add-step" disabled={busy} onclick={add}><Plus size={18} /><span>Add step</span></button>
     <div class="editor-footer"><span>{draft.steps.length} {draft.steps.length === 1 ? "step" : "steps"} in this pipeline</span>{#if editing}<Button variant="danger" disabled={busy} onclick={() => { deleting = true; }}><Trash2 size={16} /> Delete pipeline</Button>{/if}</div>
    </form>
    <ConfirmationDialog bind:open={deleting} title="Delete pipeline?" loading={busy} onconfirm={() => save(true)}>Existing tasks retain their pipeline ID; new runs use the current project configuration.</ConfirmationDialog>
   {/if}
  </section>
 </div>
{/if}

<style>
 .pipeline-workbench { display:grid; grid-template-columns:15rem minmax(0,1fr); min-height:calc(100vh - 12rem); border:1px solid var(--border); border-radius:.8rem; background:var(--surface-raised); overflow:hidden; box-shadow:0 12px 30px #0003; }
 .pipeline-sidebar { padding:1rem; background:#16171b; border-right:1px solid var(--border); }.sidebar-heading { display:flex; justify-content:space-between; align-items:center; }.sidebar-heading h2 { font-size:1rem; margin:.15rem 0 0; }.count { border-radius:999px; background:#28344f; color:#aac2ff; font-size:.78rem; font-weight:700; padding:.2rem .5rem; }.pipeline-sidebar .muted { font-size:.82rem; margin:1rem 0; }
 .pipeline-list { display:grid; gap:.35rem; }.pipeline-item { display:grid; grid-template-columns:auto 1fr auto; align-items:center; gap:.65rem; width:100%; text-align:left; border:1px solid transparent; border-radius:.55rem; padding:.7rem; background:transparent; color:#dedee2; cursor:pointer; font:inherit; }.pipeline-item:hover { background:#202126; border-color:#393a42; }.pipeline-item.selected { background:#242a38; border-color:#3c4a68; }.pipeline-item-icon { display:grid; place-items:center; color:#9db7ff; }.pipeline-item strong,.pipeline-item small { display:block; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }.pipeline-item small { color:#92939b; font-size:.75rem; margin-top:.15rem; }.empty-library { display:grid; justify-items:center; text-align:center; gap:.45rem; padding:2rem .5rem; color:#92939b; font-size:.8rem; }.empty-library strong { color:#e8e8eb; }.agent-warning { display:flex; gap:.55rem; padding:.75rem; border:1px solid #634d22; border-radius:.55rem; background:#382f1e; color:#f7e4b5; font-size:.76rem; line-height:1.4; }.agent-warning span { display:block; margin-top:.2rem; }
 .editor { min-width:0; background:#1b1c20; }.editor-placeholder { display:grid; justify-items:center; align-content:center; min-height:39rem; text-align:center; padding:2rem; }.editor-placeholder p { max-width:31rem; color:#92939b; line-height:1.55; margin:.5rem 0 1.3rem; }.placeholder-icon { display:grid; place-items:center; width:3.5rem; height:3.5rem; border-radius:1rem; color:#a9c2ff; background:#28344f; }
 .editor-toolbar { display:flex; justify-content:space-between; gap:1rem; align-items:flex-end; padding:1.5rem 1.5rem 1rem; border-bottom:1px solid #303137; }.editor-toolbar :global(.field) { margin:0; min-width:min(22rem, 100%); }.toolbar-actions { display:flex; gap:.5rem; flex-wrap:wrap; }.flow-caption { display:flex; justify-content:space-between; padding:.75rem 2rem; color:#85868f; font-size:.76rem; background:#17181c; border-bottom:1px solid #303137; }.flow-caption span:nth-child(2) { color:#9db7ff; font-weight:700; }
 .step-flow { list-style:none; padding:1.5rem 2rem .5rem; margin:0; background:linear-gradient(90deg,#1b1c20,#17191f 50%,#1b1c20); }.step-node { position:relative; }.flow-line { display:grid; place-items:center; height:2.2rem; color:#7897e8; }.step-node:first-child .flow-line { display:none; }.step-card { border:1px solid #393a42; border-radius:.7rem; overflow:hidden; background:#1d1e22; box-shadow:0 3px 10px #0003; }.step-header { display:flex; align-items:center; gap:.75rem; padding:.8rem 1rem; background:#202126; border-bottom:1px solid #303137; }.step-number { display:grid; place-items:center; flex:none; width:1.8rem; height:1.8rem; border-radius:50%; background:#587bd0; color:#fff; font-size:.8rem; font-weight:800; }.step-title { min-width:0; flex:1; border:0; padding:0; background:transparent; text-align:left; font:inherit; cursor:pointer; }.step-title:hover strong { color:#a9c2ff; }.step-title strong { display:block; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; color:#e8e8eb; margin:.1rem 0; }.step-controls { display:flex; align-items:center; gap:.2rem; }.icon-button { display:grid; place-items:center; width:2rem; height:2rem; border:0; border-radius:.4rem; background:transparent; color:#a7a8b0; cursor:pointer; }.icon-button:hover:not(:disabled) { background:#2a2d35; color:#a9c2ff; }.icon-button:disabled { opacity:.35; cursor:not-allowed; }:global(.drag-hint) { color:#6d6e76; }.step-body { display:grid; grid-template-columns:1fr 1fr; gap:1rem; padding:1rem; }.remove-step { color:#e3858b; }.remove-step:hover:not(:disabled) { color:#ffadb2; background:#3a2024; }.add-step { display:flex; align-items:center; justify-content:center; gap:.45rem; width:calc(100% - 4rem); margin:.5rem 2rem 1.5rem; border:1px dashed #536686; border-radius:.65rem; padding:.8rem; background:#1b2331; color:#a9c2ff; font:inherit; font-weight:700; cursor:pointer; }.add-step:hover:not(:disabled) { background:#26344f; }.add-step:disabled { opacity:.5; cursor:not-allowed; }.empty-flow { margin:0 2rem 1rem; padding:.75rem; color:#f7e4b5; text-align:center; background:#382f1e; border-radius:.5rem; }.editor-footer { display:flex; justify-content:space-between; align-items:center; padding:1rem 1.5rem; border-top:1px solid #e7eaf0; color:#92939b; font-size:.8rem; }
 .route-overview { display:grid; gap:.35rem; padding:.65rem 1rem .8rem; margin:0; list-style:none; border-top:1px solid #303137; }.route-overview li { display:flex; align-items:center; gap:.55rem; min-width:0; color:#c9cad0; font-size:.78rem; }.route-outcome { padding:.15rem .4rem; border:1px solid #39445d; border-radius:999px; background:#242a38; color:#b5c9ff; }.route-destination { overflow:hidden; text-overflow:ellipsis; white-space:nowrap; color:#c9cad0; }.route-overview .no-routes { color:#92939b; font-style:italic; }
 .step-full-width { grid-column:1 / -1; }
 .transition-editor { grid-column:1 / -1; margin-top:.25rem; padding-top:1.25rem; border-top:1px solid #303137; }.transition-heading { display:flex; justify-content:space-between; gap:1rem; margin-bottom:1rem; }.transition-heading .eyebrow { margin:0 0 .2rem; }.transition-heading h3 { margin:0; color:#e8e8eb; font-size:.9rem; }.transition-heading p { margin:.3rem 0 0; color:#92939b; font-size:.78rem; line-height:1.45; }.transition-list { display:grid; gap:.65rem; padding:0; margin:0 0 .85rem; list-style:none; }.transition-card { display:grid; grid-template-columns:4.2rem minmax(0,1fr) auto minmax(0,1fr) auto; align-items:end; gap:.6rem; padding:.8rem; border:1px solid #393a42; border-radius:.6rem; background:#191a1e; }.transition-card :global(.field) { margin:0; }.route-number { align-self:center; color:#85868f; font-size:.72rem; font-weight:650; }.route-arrow { align-self:center; color:#7897e8; font-size:1.1rem; }.remove-route { display:grid; place-items:center; width:2rem; height:2rem; border:0; border-radius:.4rem; background:transparent; color:#e3858b; cursor:pointer; }.remove-route:hover:not(:disabled) { background:#3a2024; color:#ffadb2; }.remove-route:disabled { opacity:.45; cursor:not-allowed; }.sequential-route { display:flex; flex-direction:column; gap:.2rem; margin-bottom:.85rem; padding:.8rem; border:1px dashed #444650; border-radius:.6rem; background:#17181c; }.sequential-route span { color:#85868f; font-size:.7rem; text-transform:uppercase; letter-spacing:.06em; }.sequential-route strong { color:#c9cad0; font-size:.8rem; }
 @media (max-width: 720px) { .pipeline-workbench { min-height:0; } .transition-card { grid-template-columns:1fr; align-items:stretch; }.route-number { align-self:auto; }.route-arrow { display:none; }.remove-route { justify-self:end; margin-top:-2.5rem; } .pipeline-workbench { grid-template-columns:1fr; }.pipeline-sidebar { border-right:0; border-bottom:1px solid #303137; }.pipeline-list { grid-template-columns:repeat(auto-fit,minmax(12rem,1fr)); }.editor-toolbar { align-items:stretch; flex-direction:column; }.editor-toolbar :global(.field) { min-width:0; }.step-flow { padding:1rem; }.step-body { grid-template-columns:1fr; }.add-step { width:calc(100% - 2rem); margin-inline:1rem; }.flow-caption { padding-inline:1rem; }.flow-caption span:nth-child(2) { display:none; } }
</style>
