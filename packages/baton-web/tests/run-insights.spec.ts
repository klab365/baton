import { expect, test } from "@playwright/test";

for (const status of ["running", "succeeded"]) {
	test(`shows persisted run insights for ${status} runs`, async ({ page }) => {
		const run = {
			id: "run-insights",
			pipelineId: "factory",
			task: "Example",
			startedAt: "2026-01-01T00:00:00Z",
			endedAt: status === "running" ? null : "2026-01-01T00:00:01Z",
			durationMs: 1000,
			status,
			currentStep: status === "running" ? "build" : null,
			taskId: null,
			events: [],
			trace: [],
			pendingActions: [],
			configSnapshot: {
				agents: [{ id: "builder", thinkingLevel: "high" }],
				pipelines: [],
			},
			steps: [
				{
					stepId: "build",
					agentId: "builder",
					attempt: 1,
					status: "succeeded",
					durationMs: 0,
					input: null,
					output: "saved result",
					error: null,
					usage: {
						inputTokens: 0,
						outputTokens: 3,
						cacheReadTokens: null,
						cacheWriteTokens: null,
						estimatedCost: "0",
						currency: "USD",
						priceUnit: "perMillionTokens",
						coverage: "complete",
						priceSource: "test",
						priceCheckedAt: "2026-01-01T00:00:00Z",
					},
				},
				{
					stepId: "review",
					agentId: "reviewer",
					attempt: 2,
					status: status === "running" ? "running" : "succeeded",
					durationMs: null,
					input: null,
					output: null,
					error: null,
					usage: {
						inputTokens: 10,
						outputTokens: 2,
						cacheReadTokens: 0,
						cacheWriteTokens: 0,
						estimatedCost: "0.02",
						currency: "USD",
						priceUnit: "perMillionTokens",
						coverage: "complete",
						priceSource: "test",
					},
				},
			],
		};
		await page.route("**/api/**", (route) => {
			const path = new URL(route.request().url()).pathname;
			if (path === "/api/runs/run-insights/events") return route.abort();
			if (path === "/api/runs/run-insights")
				return route.fulfill({ json: run });
			return route.fulfill({
				json: { status: "ready", name: "Test", config: { pipelines: [] } },
			});
		});
		await page.goto("/runs/run-insights");
		await expect(page.locator("body")).toContainText("Attempts:");
		await expect(page.getByText(/recorded step duration: 0 ms \(/)).toBeVisible(
			{ timeout: 15000 },
		);
		await expect(page.getByText(/Input tokens:/)).toBeVisible();
		await expect(page.getByText(/Run cost: 0.02 USD/)).toBeVisible();
		await expect(page.getByText("saved result", { exact: true })).toBeVisible();
		await expect(
			page.getByText(
				"Requested thinking level: high (from run configuration snapshot; provider application is not confirmed).",
				{ exact: true },
			),
		).toBeVisible();
	});
}

for (const { label, legacy, reason } of [
	{
		label: "a stored loop pause",
		legacy: false,
		reason: "Review loop: step review kept finding F-1 open for 3 attempts",
	},
	{
		label: "a loop pause from an older version",
		legacy: true,
		reason:
			"Possible unproductive loop: step review reported the same unresolved outcome and summary 3 times (threshold 3). Review the attempts and worktree, then respond to continue or cancel.",
	},
]) {
	test(`explains ${label} and sends human guidance`, async ({ page }) => {
		const run = {
			id: "run-loop",
			pipelineId: "factory",
			task: "Example",
			startedAt: "2026-01-01T00:00:00Z",
			status: "waitingHuman",
			currentStep: "build",
			events: [
				{
					message: legacy ? reason : "Step review completed",
					occurredAt: "2026-01-01T00:00:01Z",
				},
			],
			reviewPause: legacy ? undefined : reason,
			steps: [
				{
					stepId: "review",
					agentId: "reviewer",
					attempt: 3,
					status: "succeeded",
					outcome: "revise",
					output: "Missing test",
				},
			],
			trace: [],
			pendingActions: ["completed"],
			configSnapshot: null,
		};
		let response = "";
		await page.route("**/api/**", (route) => {
			const path = new URL(route.request().url()).pathname;
			if (path.endsWith("/events")) return route.abort();
			if (path.endsWith("/actions")) {
				response = route.request().postDataJSON().response;
				return route.fulfill({ json: run });
			}
			if (path === "/api/runs/run-loop") return route.fulfill({ json: run });
			return route.fulfill({
				json: { status: "ready", name: "Test", config: { pipelines: [] } },
			});
		});
		await page.goto("/runs/run-loop");
		await expect(page.getByText(reason, { exact: true })).toBeVisible({
			timeout: 15000,
		});
		await expect(
			page.getByText("Latest progress or blocker (review): Missing test"),
		).toBeVisible();
		await page
			.getByLabel("Your response (optional)")
			.fill("Add the missing test");
		await page.getByRole("button", { name: "Send response" }).click();
		await expect.poll(() => response).toBe("Add the missing test");
	});
}

test("shows the persisted pipeline exhaustion reason", async ({ page }) => {
	const reason = "Pipeline exhausted maxAttempts limit of 50";
	await page.route("**/api/**", (route) => {
		const path = new URL(route.request().url()).pathname;
		if (path === "/api/runs/run-limit/events") return route.abort();
		if (path === "/api/runs/run-limit")
			return route.fulfill({
				json: {
					id: "run-limit",
					pipelineId: "factory",
					task: "Example",
					startedAt: "2026-01-01T00:00:00Z",
					status: "limitExhausted",
					currentStep: null,
					events: [
						{
							runId: "run-limit",
							status: "limitExhausted",
							occurredAt: "2026-01-01T00:00:01Z",
							message: reason,
						},
					],
					steps: [],
					trace: [],
					pendingActions: [],
					configSnapshot: null,
				},
			});
		return route.fulfill({
			json: { status: "ready", name: "Test", config: { pipelines: [] } },
		});
	});
	await page.goto("/runs/run-limit");
	await expect(
		page
			.getByRole("region", { name: "Run overview" })
			.getByText(reason, { exact: true }),
	).toBeVisible({ timeout: 15000 });
});
