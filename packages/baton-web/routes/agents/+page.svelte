<script lang="ts">
import { invalidateAll } from "$app/navigation";
import { onDestroy } from "svelte";
import Plus from "@lucide/svelte/icons/plus";
import Trash2 from "@lucide/svelte/icons/trash-2";
import AssignedResources from "../../components/AssignedResources.svelte";
import Button from "../../components/Button.svelte";
import ConfirmationDialog from "../../components/ConfirmationDialog.svelte";
import EmptyState from "../../components/EmptyState.svelte";
import Field from "../../components/Field.svelte";
import MultilineInput from "../../components/MultilineInput.svelte";
import PageHeader from "../../components/PageHeader.svelte";
import ResourceSelect from "../../components/ResourceSelect.svelte";
import type { Agent } from "../../lib/generated/Agent";
import type { RuntimeModel } from "../../lib/generated/RuntimeModel";

const tools = ["read", "list", "search", "shell", "write", "edit"];

type Configuration = {
	revision: string;
	agents: Agent[];
	skills: { id: string; description: string }[];
};
let { data } = $props();
const config = $derived(data.configuration as Configuration | null);
let draft = $state<Agent | null>(null);
let revision = $state("");
let editing = $state(false);
let busy = $state(false);
let error = $state("");
let message = $state("");
let messageTimer: ReturnType<typeof setTimeout> | undefined;
onDestroy(() => clearTimeout(messageTimer));
let deleting = $state(false);
const piDefault = "runtime-default";
let piModels = $state<RuntimeModel[]>([]);
let piModelsLoading = $state(false);
let piModelsError = $state("");
const piModelItems = $derived.by(() => {
	const ids = new Set(
		piModels.map(({ provider, model }) => `${provider}/${model}`),
	);
	if (draft?.provider === "pi" && draft.model) ids.add(draft.model);
	return [
		{ id: piDefault, name: "Pi default" },
		...Array.from(ids, (id) => ({ id })),
	];
});

function open(agent?: Agent) {
	if (!config || busy) return;
	draft = agent
		? {
				...structuredClone(agent),
				allowedTools: (agent.allowedTools ?? [...tools]).filter(
					(tool) => tool !== "report_outcome",
				),
				model: agent.model ?? null,
			}
		: {
				id: crypto.randomUUID(),
				instructions: "",
				provider: "pi",
				model: null,
				credentialId: null,
				skillIds: [],
				allowedTools: [],
			};
	revision = config.revision;
	editing = Boolean(agent);
	error = "";
	message = "";
	if (draft.provider === "pi") void loadPiModels();
}
function selectRuntime(provider: Agent["provider"]) {
	if (!draft || draft.provider === provider) return;
	draft.provider = provider;
	draft.credentialId = null;
	draft.model = null;
	if (provider === "pi") void loadPiModels();
}
async function loadPiModels() {
	if (piModelsLoading) return;
	piModelsLoading = true;
	piModelsError = "";
	try {
		const response = await fetch("/api/agents/pi/models");
		if (!response.ok)
			throw new Error(
				(await response.json()).error ?? "Could not list Pi models",
			);
		piModels = await response.json();
	} catch (cause) {
		piModelsError =
			cause instanceof Error ? cause.message : "Could not list Pi models";
	} finally {
		piModelsLoading = false;
	}
}
async function save(remove = false) {
	if (!draft) return;
	busy = true;
	error = "";
	message = "";
	clearTimeout(messageTimer);
	try {
		const response = await fetch(
			`/api/agents${editing ? `/${encodeURIComponent(draft.id)}` : ""}`,
			{
				method: remove ? "DELETE" : editing ? "PUT" : "POST",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify({ revision, ...(remove ? {} : { agent: draft }) }),
			},
		);
		if (!response.ok) {
			const body = await response.json();
			throw new Error(body.error ?? "Could not save agent.");
		}
		if (remove) draft = null;
		deleting = false;
		await invalidateAll();
		if (!remove) {
			editing = true;
			revision = config?.revision ?? revision;
		}
		message = remove ? "Agent deleted." : "Agent saved.";
		messageTimer = setTimeout(() => {
			message = "";
		}, 3000);
	} catch (cause) {
		error = cause instanceof Error ? cause.message : "Could not save agent.";
	} finally {
		busy = false;
	}
}
</script>

<svelte:head><title>Agents · Baton</title></svelte:head>
<PageHeader title="Agents" description="Define reusable roles for pipeline steps.">
	{#snippet actions()}<Button disabled={!config || busy} onclick={() => open()}><Plus size={17} /> Create agent</Button>{/snippet}
</PageHeader>
{#if error}<p role="alert" class="status status-error">{error}</p>{/if}
{#if message}<p role="status" class="status status-success">{message}</p>{/if}
{#if !config}
	<EmptyState title="Configuration unavailable" description="Initialize or repair project configuration in Settings before editing agents." />
{:else}
	<div class="agents-layout">
		<aside aria-label="Agent library" class="agent-list">
			<div class="list-heading"><strong>Your agents</strong><span>{config.agents.length}</span></div>
			{#each config.agents as agent (agent.id)}
				<button class:selected={draft?.id === agent.id} class="agent-item" disabled={busy} onclick={() => open(agent)}><span><strong>{agent.id}</strong><small>{agent.model || "No model selected"}</small></span></button>
			{:else}<p class="muted">No agents yet. Create a reusable role for your pipelines.</p>{/each}
		</aside>
		<section class="agent-editor">
			{#if !draft}
				<EmptyState title="Select or create an agent" description="Agents hold instructions, provider credentials, model and skills." />
			{:else}
				<form onsubmit={(event) => { event.preventDefault(); if (draft?.provider === "pi") draft.model = draft.model?.trim() || null; save(); }}>
					<div class="editor-header"><div><span class="eyebrow">{editing ? "Editing agent" : "New agent"}</span>{#if !editing}<h2>{draft.id || "Untitled agent"}</h2>{/if}</div><div><Button variant="secondary" disabled={busy} onclick={() => { draft = null; error = ""; }}>Cancel</Button> <Button type="submit" loading={busy}>Save agent</Button></div></div>
					<section class="form-section" aria-labelledby="agent-runtime-heading"><header><span class="eyebrow">Runtime</span><h3 id="agent-runtime-heading">Identity and model</h3></header><div class="form-grid">
						<div class="agent-id-field"><Field label="Agent ID" for="agent-id" required hint="IDs cannot be changed after creation.">{#snippet children({ describedBy })}<input id="agent-id" bind:value={draft!.id} required disabled={busy || editing} aria-describedby={describedBy} />{/snippet}</Field></div>
						<Field label="Runtime" for="agent-provider" required hint="Pi uses its local CLI authentication and does not use a Baton credential.">{#snippet children({ describedBy })}<ResourceSelect id="agent-provider" value={draft!.provider} items={[{ id: "pi", name: "Pi CLI" }, { id: "fake", name: "Fake" }]} placeholder="Select runtime" label="Agent runtime" {describedBy} disabled={busy} onValueChange={(provider) => selectRuntime(provider as Agent["provider"])} />{/snippet}</Field>
					{#if draft.provider === "rig"}
						<p class="status-error">Rig is no longer supported. Select Pi CLI to migrate this agent.</p>
					{:else if draft.provider === "pi"}
						<Field label="Pi model" for="pi-model" hint="Models come from the local Pi CLI. Pi default uses its configured model.">
							{#snippet children({ describedBy })}
								{#if piModelsError}
									<input id="pi-model" bind:value={draft!.model} placeholder="provider/model-id (optional)" disabled={busy} aria-describedby={describedBy} />
									<small role="alert" class="status-error">{piModelsError}</small>
								{:else}
									<ResourceSelect id="pi-model" value={piModelsLoading ? undefined : draft!.model ?? piDefault} items={piModelItems} placeholder="Loading Pi models…" label="Available Pi models" {describedBy} showId={false} disabled={busy || piModelsLoading} onValueChange={(model) => { if (draft?.provider === "pi") draft.model = model === piDefault ? null : model; }} />
								{/if}
							{/snippet}
						</Field>
					{/if}
					<Field label="Thinking level" for="agent-thinking-level" hint="Pi forwards the selected level to its CLI. Fake runtime does not support thinking levels.">{#snippet children({ describedBy })}<ResourceSelect id="agent-thinking-level" value={draft!.thinkingLevel ?? "unset"} items={[{ id: "unset", name: "Runtime default" }, ...["off", "minimal", "low", "medium", "high", "xhigh", "max"].map((id) => ({ id, name: id }))]} placeholder="Runtime default" label="Agent thinking level" {describedBy} disabled={busy} onValueChange={(value) => { if (draft) { if (value === "unset") delete draft.thinkingLevel; else draft.thinkingLevel = value as NonNullable<Agent["thinkingLevel"]>; } }} />{/snippet}</Field>
					</div></section>
					<section class="form-section" aria-labelledby="agent-instructions-heading"><header><span class="eyebrow">Instructions</span><h3 id="agent-instructions-heading">Behavior</h3></header><Field label="Instructions" for="agent-prompt" required hint="Define this agent’s reusable role, scope, and response style.">{#snippet children({ describedBy })}<MultilineInput id="agent-prompt" name="instructions" bind:value={draft!.instructions} rows={6} placeholder="Describe this agent's role and behavior." disabled={busy} {describedBy} required />{/snippet}</Field>
					</section>
					<section class="references form-section" aria-label="Tools">
						<AssignedResources id="agent-add-tool" title="Tools" label="Assigned tools" addLabel="Add tool" emptyMessage="No tools assigned." items={tools.map((id) => ({ id }))} selected={draft!.allowedTools ?? []} disabled={busy} onChange={(selected) => { if (draft) draft.allowedTools = selected; }} />
						<p class="muted">Baton automatically provides the report_outcome control tool to Pi pipeline agents. Other tool selections are not a security sandbox. Shell commands can access and modify files outside the worktree, even without write or edit.</p>
					</section>
					<section class="references form-section" aria-label="Skills">
						<AssignedResources id="agent-add-skill" title="Skills" label="Assigned skills" addLabel="Add skill" emptyMessage="No skills assigned." items={config.skills} selected={draft.skillIds} disabled={busy} onChange={(selected) => { if (draft) draft.skillIds = selected; }} />
					</section>
					{#if editing}<div class="delete-row"><Button variant="danger" disabled={busy} onclick={() => deleting = true}><Trash2 size={16} /> Delete agent</Button></div>{/if}
				</form>
				<ConfirmationDialog bind:open={deleting} title="Delete agent?" loading={busy} onconfirm={() => save(true)}>This cannot be undone. Agents used by a pipeline cannot be deleted until the pipeline step is changed or removed.</ConfirmationDialog>
			{/if}
		</section>
	</div>
{/if}

<style>
	.agents-layout { display:grid; grid-template-columns:15rem minmax(0,1fr); min-height:calc(100vh - 12rem); border:1px solid #303137; border-radius:.7rem; background:#1b1c20; overflow:hidden; box-shadow:0 12px 30px #0002; }.agent-list { padding:1rem; background:#16171b; border-right:1px solid #303137; }.list-heading { display:flex; justify-content:space-between; margin-bottom:.8rem; }.list-heading span { background:#28344f; border-radius:999px; padding:.1rem .45rem; color:#aac2ff; font-size:.8rem; }.agent-item { display:flex; gap:.65rem; width:100%; padding:.7rem; border:1px solid transparent; border-radius:.5rem; background:transparent; text-align:left; color:#dedee2; cursor:pointer; }.agent-item:hover,.agent-item.selected { border-color:#3c4a68; background:#242a38; }.agent-item span { min-width:0; }.agent-item strong,.agent-item small { display:block; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }.agent-item small { color:#92939b; font-size:.75rem; }.agent-editor { padding:1.5rem; }.editor-header { display:flex; align-items:start; justify-content:space-between; gap:1rem; margin-bottom:1.5rem; }.editor-header h2 { margin:.2rem 0 0; }.form-section { margin-top:1.5rem; padding-top:1.25rem; border-top:1px solid #303137; }.editor-header + .form-section { margin-top:0; }.form-section > header { margin-bottom:1rem; }.form-section h3 { margin:.15rem 0 0; color:#e8e8eb; font-size:.95rem; }.form-grid { display:grid; grid-template-columns:repeat(2,minmax(0,1fr)); gap:1rem; }.agent-id-field { grid-column:1/-1; }.form-grid :global(.field) { display:grid; grid-template-rows:auto auto auto; align-content:start; margin:0; }.form-grid :global(.field-hint) { margin:.3rem 0; }.references .muted { font-size:.85rem; }.delete-row { display:flex; justify-content:flex-end; margin-top:1.5rem; padding-top:1rem; border-top:1px solid #303137; } @media (max-width:720px) { .agents-layout { min-height:0; } .agents-layout,.form-grid { grid-template-columns:1fr; }.form-grid :global(.field) { grid-template-rows:auto auto auto; }.agent-list { border-right:0; border-bottom:1px solid #303137; }.editor-header { flex-direction:column; } }
</style>
