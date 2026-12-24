import { expect, test } from "@playwright/test";

test("mobile navigation shows every destination without horizontal scrolling", async ({
	page,
}) => {
	await page.setViewportSize({ width: 390, height: 844 });
	await page.route("**/api/**", async (route) => {
		const path = new URL(route.request().url()).pathname;
		if (path === "/api/project")
			return route.fulfill({ json: { status: "ready", name: "Test" } });
		if (path === "/api/version")
			return route.fulfill({ json: { version: "test" } });
		if (["/api/tasks", "/api/runs"].includes(path))
			return route.fulfill({ json: [] });
		return route.fulfill({ json: {} });
	});
	await page.goto("/");
	const nav = page.locator(".primary-nav");
	await expect
		.poll(() =>
			nav.evaluate((element) => element.scrollWidth <= element.clientWidth),
		)
		.toBe(true);
	for (const name of [
		"Overview",
		"Task board",
		"Runs",
		"Agents",
		"Pipelines",
		"Skills",
	]) {
		await expect(nav.getByRole("link", { name })).toBeInViewport({ ratio: 1 });
	}
	await page
		.getByRole("link", { name: /runtime setup/i })
		.first()
		.click();
	await expect(
		page.getByRole("heading", { name: "Pi CLI setup" }),
	).toBeVisible();
});
