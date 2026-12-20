import type { LayoutLoad } from "./$types";

export const ssr = false;

export const load: LayoutLoad = async ({ fetch }) => {
	let response: Response;
	try {
		response = await fetch("/api/project");
		if (!response.ok) throw new Error("Could not load project.");
	} catch {
		return { project: { status: "unavailable" }, version: null };
	}
	const project = await response
		.json()
		.catch(() => ({ status: "unavailable" }));
	let version: string | null = null;
	try {
		const versionResponse = await fetch("/api/version");
		if (versionResponse.ok) {
			const body: unknown = await versionResponse.json();
			if (
				typeof body === "object" &&
				body !== null &&
				"version" in body &&
				typeof body.version === "string"
			) {
				version = body.version;
			}
		}
	} catch {
		// A version lookup failure must not prevent the project from opening.
	}
	return { project, version };
};
