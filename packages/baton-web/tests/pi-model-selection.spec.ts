import { expect, test } from "@playwright/test";
import type { Agent } from "../lib/generated/Agent";

test("an agent can switch to Pi and select a model", async ({ page }) => {
	let savedAgent: Agent = {
		id: "pi-agent",
		instructions: "Write clearly",
		provider: "fake",
		model: null,
		skillIds: [],
	};
	await page.route("**/api/**", async (route) => {
		const request = route.request();
		switch (new URL(request.url()).pathname) {
			case "/api/project":
				return route.fulfill({ json: { status: "ready", name: "Test" } });
			case "/api/agents/pi/models":
				return route.fulfill({
					json: [{ provider: "openrouter", model: "org/model" }],
				});
			case "/api/agents":
			case "/api/agents/pi-agent":
				if (request.method() !== "GET") {
					savedAgent = request.postDataJSON().agent;
					return route.fulfill({ status: 204 });
				}
				return route.fulfill({
					json: {
						revision: "current",
						agents: [savedAgent],
						skills: [],
					},
				});
			default:
				return route.fulfill({ json: {} });
		}
	});

	await page.goto("/agents");
	await page.getByRole("button", { name: /pi-agent/ }).click();
	await page.getByRole("combobox", { name: "Runtime (required)" }).click();
	await page.getByRole("option", { name: "Pi CLI" }).click();
	const model = page.getByRole("combobox", { name: "Pi model" });
	await expect(model).toContainText("Pi default");
	await model.click();
	await page.getByRole("option", { name: "openrouter/org/model" }).click();
	await page.getByLabel("Thinking level").click();
	await page.getByRole("option", { name: "high", exact: true }).click();
	await page.getByRole("button", { name: "Save agent" }).click();
	await expect.poll(() => savedAgent?.model).toBe("openrouter/org/model");

	await page.reload();
	await page.getByRole("button", { name: /pi-agent/ }).click();
	await expect(model).toContainText("openrouter/org/model");
	await expect(page.getByLabel("Thinking level")).toContainText("high");
	await model.click();
	await page.getByRole("option", { name: "Pi default" }).click();
	await page.getByRole("button", { name: "Save agent" }).click();
	await expect.poll(() => savedAgent?.model).toBeNull();
});
