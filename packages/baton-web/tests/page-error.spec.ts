import { expect, test } from "@playwright/test";

test("failed page load offers a retry that recovers", async ({ page }) => {
	let fail = true;
	await page.route("**/api/**", async (route) => {
		const path = new URL(route.request().url()).pathname;
		if (path === "/api/project")
			return route.fulfill({ json: { status: "ready", name: "Test" } });
		if (path === "/api/version")
			return route.fulfill({ json: { version: "test" } });
		if (path === "/api/tasks" && fail) return route.abort();
		return route.fulfill({ json: [] });
	});
	await page.goto("/");
	await expect(page.getByRole("alert")).toContainText("could not be loaded");
	fail = false;
	await page.getByRole("button", { name: "Try again" }).click();
	await expect(page.getByRole("heading", { name: "Overview" })).toBeVisible();
});

test("unavailable backend displays a recovery action", async ({ page }) => {
	let fail = true;
	await page.route("**/api/**", async (route) => {
		const path = new URL(route.request().url()).pathname;
		if (fail) return route.abort();
		if (path === "/api/project")
			return route.fulfill({ json: { status: "ready", name: "Test" } });
		if (path === "/api/version")
			return route.fulfill({ json: { version: "test" } });
		return route.fulfill({ json: [] });
	});
	await page.goto("/");
	await expect(page.getByRole("alert")).toContainText(
		"connect to the Baton backend",
	);
	fail = false;
	await page.getByRole("button", { name: "Try again" }).click();
	await expect(page.getByRole("heading", { name: "Overview" })).toBeVisible();
});
