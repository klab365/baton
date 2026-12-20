<script lang="ts">
import { page } from "$app/state";
import Button from "../components/Button.svelte";
import StatusMessage from "../components/StatusMessage.svelte";
</script>

<svelte:head><title>Page error · Baton</title></svelte:head>

<h1>{page.status === 404 ? "Page not found" : "Could not load page"}</h1>
<StatusMessage tone="error">
	{#if page.status === 404}
		The requested page could not be found.
	{:else}
		This page could not be loaded. Check your connection and try again.
	{/if}
</StatusMessage>
<p><Button onclick={() => location.reload()}>Try again</Button></p>
