<script lang="ts">
import PageHeader from "../../components/PageHeader.svelte";
</script>

<svelte:head><title>Settings · Baton</title></svelte:head>
<PageHeader title="Settings" description="Coding-agent runtimes manage their own provider credentials." />

<section aria-labelledby="runtime-setup">
	<h2 id="runtime-setup">Pi CLI setup</h2>
	<p>Install Pi on the machine running Baton and sign in directly in Pi under the same user account. Check available models with <code>pi --list-models</code>.</p>
	<p>Use <a href="/agents">Agents</a> to choose a model for an agent or keep Pi's configured default.</p>
</section>
