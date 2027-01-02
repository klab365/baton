<script lang="ts">
import "../app.css";
import { page } from "$app/state";
import { invalidateAll } from "$app/navigation";
import Activity from "@lucide/svelte/icons/activity";
import Boxes from "@lucide/svelte/icons/boxes";
import CheckSquare from "@lucide/svelte/icons/check-square";
import GitBranch from "@lucide/svelte/icons/git-branch";
import History from "@lucide/svelte/icons/history";
import Settings2 from "@lucide/svelte/icons/settings-2";
import Workflow from "@lucide/svelte/icons/workflow";
import Sparkles from "@lucide/svelte/icons/sparkles";
import Button from "../components/Button.svelte";
import StatusMessage from "../components/StatusMessage.svelte";

let { data, children } = $props();
let setupError = $state("");
let settingUp = $state(false);

async function initializeProject() {
	settingUp = true;
	setupError = "";
	try {
		const response = await fetch("/api/project/initialize", { method: "POST" });
		if (!response.ok) {
			setupError =
				response.status === 409
					? "A project configuration already exists."
					: "Project setup failed.";
			return;
		}
		await invalidateAll();
	} catch {
		setupError = "Could not connect to the Baton backend.";
	} finally {
		settingUp = false;
	}
}
const navigation = [
	{ href: "/", label: "Overview", icon: Activity },
	{ href: "/tasks", label: "Task board", icon: CheckSquare },
	{ href: "/runs", label: "Runs", icon: History },
	{ href: "/agents", label: "Agents", icon: Boxes },
	{ href: "/pipelines", label: "Pipelines", icon: Workflow },
	{ href: "/skills", label: "Skills", icon: Sparkles },
];
</script>

<svelte:head>
	<title>Baton</title>
	<meta name="description" content="Baton is a Software Factory Runtime: define your development process in YAML and run it with AI agents, automated checks and human decisions." />
</svelte:head>

{#if data.project.status === "unavailable"}
	<main class="setup">
		<h1>Could not load project</h1>
		<StatusMessage tone="error">Could not connect to the Baton backend. Check your connection and try again.</StatusMessage>
		<p><Button onclick={() => location.reload()}>Try again</Button></p>
	</main>
{:else if data.project.status === "missing"}
	<main class="setup">
		<p class="eyebrow">Set up Baton{data.version ? ` · v${data.version}` : ""}</p>
		<h1>{data.project.name}</h1>
		<p class="lead">This project does not have a Baton configuration yet.</p>
		<dl><dt>Project directory</dt><dd>{data.project.directory}</dd></dl>
		<p class="muted">Setup creates project metadata at <code>.baton/project.yml</code>.</p>
		{#if setupError}<StatusMessage tone="error">{setupError}</StatusMessage>{/if}
		<Button onclick={initializeProject} disabled={settingUp}>{settingUp ? "Setting up…" : "Set up project"}</Button>
	</main>
{:else if data.project.status === "invalid"}
	<main class="setup">
		<p class="eyebrow">Configuration error{data.version ? ` · Baton v${data.version}` : ""}</p>
		<h1>Could not open this Baton project</h1>
		<StatusMessage tone="error" title="Configuration needs attention">{data.project.message}</StatusMessage>
		<p class="muted">The existing configuration has not been changed.</p>
	</main>
{:else}
	<div class="app-shell">
		<aside class="sidebar" aria-label="Main navigation">
			<a class="brand" href="/" aria-label="Baton overview"><span class="brand-mark"><GitBranch size={19} /></span><span>Baton</span></a>
			<div class="project-block"><span class="project-dot"></span><span class="project-label">PROJECT</span><strong title={data.project.name}>{data.project.name}</strong></div>
			<nav class="primary-nav">
				{#each navigation as item}
					<a href={item.href} aria-current={page.url.pathname === item.href || (item.href !== "/" && page.url.pathname.startsWith(`${item.href}/`)) ? "page" : undefined}>
						<item.icon size={17} strokeWidth={1.8} /><span>{item.label}</span>
					</a>
				{/each}
			</nav>
			<div class="sidebar-bottom"><a href="/settings" aria-current={page.url.pathname.startsWith("/settings") ? "page" : undefined}><Settings2 size={17} /><span>Settings</span></a><div class="sidebar-footnote">Software Factory Runtime{data.version ? ` · v${data.version}` : ""}</div></div>
		</aside>
		<div class="workspace">
			<header class="mobile-header"><a class="brand" href="/"><span class="brand-mark"><GitBranch size={18} /></span>Baton</a><span class="mobile-project-name" title={data.project.name}>{data.project.name}{data.version ? ` · v${data.version}` : ""}</span></header>
			<main id="main-content" class="page-content">{@render children()}</main>
		</div>
	</div>
{/if}
