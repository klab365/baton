import { expect, test } from "bun:test";
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import baton from "./baton";
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";
import { choosePipeline, drive, manage } from "./baton";

function ui(
	overrides: Partial<Parameters<typeof drive>[2]> = {},
): Parameters<typeof drive>[2] {
	return {
		select: async () => undefined,
		editor: async () => undefined,
		confirm: async () => false,
		notify: () => {},
		setStatus: () => {},
		...overrides,
	};
}

test("selects newest attempts by global attempt number, not stored placeholder order", async () => {
	const messages: string[] = [];
	const steps = Array.from({ length: 40 }, (_, index) => ({
		stepId: `step-${index}`, attempt: 40 - index, status: "succeeded",
	}));
	steps[0] = { stepId: "latest", attempt: 41, status: "running" };
	steps[1] = { stepId: "pending-placeholder", attempt: 0, status: "pending" };
	await manage("inspect run-order", async () => ({ id: "run-order", status: "running", steps }), ui(), (text) => messages.push(text));
	expect(messages[0]).toContain("latest");
	expect(messages[0]).toContain('"stepId": "step-10"');
	expect(messages[0]).not.toContain('"stepId": "step-39"');
	expect(messages[0]).not.toContain("pending-placeholder");
});

test("bounds large cost summaries and preserves run identity and attempt details", async () => {
	const messages: string[] = [];
	const steps = Array.from({ length: 40 }, (_, attempt) => ({
		stepId: `step-${attempt}`, attempt: attempt + 1, status: "succeeded", durationMs: 1,
		usage: { estimatedCost: "0.01", priceSource: "x".repeat(1000), inputTokens: 1 },
	}));
	await manage("inspect run-long", async () => ({ id: "run-long", status: "succeeded", steps }), ui(), (text) => messages.push(text));
	expect(messages[0].length).toBeLessThanOrEqual(8000);
	expect(messages[0]).toContain("run-long");
	expect(messages[0]).toContain("step-39");
	expect(messages[0]).toContain("omittedEarlierSteps");
});

test("Pi inspection totals only complete comparable cost observations", async () => {
	const messages: string[] = [];
	await manage("inspect run-cost", async () => ({ id: "run-cost", steps: [
		{ stepId: "a", attempt: 1, status: "succeeded", usage: { estimatedCost: "0.10", currency: "USD", priceUnit: "perMillionTokens", coverage: "complete" } },
		{ stepId: "b", attempt: 2, status: "succeeded", usage: { estimatedCost: "0.20", currency: "USD", priceUnit: "perMillionTokens", coverage: "complete" } },
	] }), ui(), (text) => messages.push(text));
	expect(messages[0]).toContain("Run cost: 0.3 USD");
});

test("Pi inspection rejects totals with mixed price units", async () => {
	const messages: string[] = [];
	await manage("inspect run-mixed", async () => ({ id: "run-mixed", steps: [
		{ stepId: "a", attempt: 1, status: "succeeded", usage: { estimatedCost: "1", currency: "USD", priceUnit: "perToken", coverage: "complete" } },
		{ stepId: "b", attempt: 2, status: "succeeded", usage: { estimatedCost: "1", currency: "USD", priceUnit: "perMillionTokens", coverage: "complete" } },
	] }), ui(), (text) => messages.push(text));
	expect(messages[0]).toContain("Run cost: unavailable");
});

test("Pi inspection summarizes persisted metrics without treating missing values as zero", async () => {
	const messages: string[] = [];
	await manage("inspect run-1", async () => ({ id: "run-1", steps: [
		{ stepId: "build", attempt: 1, status: "succeeded", durationMs: 0, usage: { inputTokens: 0, outputTokens: 4, cacheReadTokens: 2, estimatedCost: "0.01", currency: "USD", priceUnit: "perMillionTokens", coverage: "complete", priceSnapshot: { input: 1 }, priceSource: "catalog", priceCheckedAt: "now" } },
		{ stepId: "build", attempt: 2, status: "failed", durationMs: null, selectedTransition: { to: "build" }, usage: { inputTokens: 1 } },
		{ stepId: "finish", attempt: 0, status: "pending" },
	] }), ui(), (text) => messages.push(text));
	expect(messages[0]).toContain("Attempts: 2 · retries: 1");
	expect(messages[0]).toContain("1 (complete) / 4 (partial) / 2 (partial) / unavailable (unavailable)");
	expect(messages[0]).toContain("Run cost: unavailable (currency/unit not recorded)");
	expect(messages[0]).toContain("Attempt costs: 0.01 · catalog · checked now");
	expect(messages[0]).toContain('"currency": "USD"');
	expect(messages[0]).toContain('"priceUnit": "perMillionTokens"');
	expect(messages[0]).toContain('"coverage": "complete"');
	expect(messages[0]).toContain("Tokens input/output/cache read/cache write: 1 (complete) / 4 (partial) / 2 (partial) / unavailable (unavailable)");
	expect(messages[0]).toContain("Duration: 0 ms (partial)");
});

test("shipped single-file Pi extension has no project-relative runtime imports", async () => {
	const source = await readFile(resolve(import.meta.dir, "baton.ts"), "utf8");
	expect(source).not.toMatch(/from [\"']\.\.?\//);
});

test("lists and inspects persisted work sessions without executing them", async () => {
	const calls: string[][] = [];
	const messages: string[] = [];
	const exec = async (args: string[]) => {
		calls.push(args);
		return args.length === 1 ? [{ id: "run-1", status: "running" }] : { id: "run-1", steps: [] };
	};
	expect(await manage("list", exec, ui(), (text) => messages.push(text))).toBe(true);
	expect(await manage("inspect run-1", exec, ui(), (text) => messages.push(text))).toBe(true);
	expect(calls).toEqual([["status"], ["status", "--run", "run-1"]]);
	expect(messages.join("\\n")).toContain("Work sessions");
	expect(messages.join("\\n")).toContain("run-1");
});

test("paginates session lists so records beyond the first page remain accessible", async () => {
	const messages: string[] = [];
	const runs = Array.from({ length: 55 }, (_, i) => ({ id: `run-${i}`, status: "succeeded" }));
	await manage("list 2", async () => runs, ui(), (text) => messages.push(text));
	expect(messages[0]).toContain("run-50");
	expect(messages[0]).toContain("Page 2 of 2");
});

test("keeps long session records reachable across bounded list pages", async () => {
	const messages: string[] = [];
	const runs = Array.from({ length: 60 }, (_, i) => ({ id: `run-${i}`, status: "succeeded", currentStep: `step-${i}-${"x".repeat(500)}` }));
	for (let page = 1; page <= 10; page++) {
		await manage(`list ${page}`, async () => runs, ui(), (text) => messages.push(text));
		const pageCount = Number(messages.at(-1)?.match(/Page \d+ of (\d+)/)?.[1]);
		if (page >= pageCount) break;
	}
	const text = messages.join("\\n");
	expect(text.length).toBeLessThan(8500 * 10);
	expect(Array.from(text.matchAll(/"id": "(run-\d+)"/g), (match) => match[1]).sort()).toEqual(runs.map((run) => run.id).sort());
	expect(text).toContain("currentStep truncated");
});

test("marks omitted work sessions and inspection data when output is bounded", async () => {
	const messages: string[] = [];
	const runs = Array.from({ length: 55 }, (_, i) => ({ id: `run-${i}`, status: "succeeded" }));
	await manage("list", async () => runs, ui(), (text) => messages.push(text));
	expect(messages[0]).toContain("Page 1 of 2");
	expect(messages[0]).toContain("next: /baton list 2");
	messages.length = 0;
	await manage("inspect run-1", async () => ({
		id: "run-1", steps: Array.from({ length: 32 }, (_, i) => ({ stepId: `step-${i}`, output: "x".repeat(1200) })),
	}), ui(), (text) => messages.push(text));
	expect(messages[0]).toContain("Work session run-1");
	expect(messages[0]).toContain("2 earlier steps omitted");
	expect(messages[0]).toContain("output truncated");
});

test("resumes a selected work session through the existing driver", async () => {
	const calls: string[][] = [];
	await manage("resume run-1", async (args) => {
		calls.push(args);
		return { status: "succeeded" };
	}, ui(), () => {});
	expect(calls).toEqual([["next", "--run", "run-1"], ["status", "--run", "run-1"]]);
});

test("refines a completed session through a new run in the same worktree", async () => {
	const calls: string[][] = [];
	const messages: string[] = [];
	const result = await manage(
		"refine",
		async (args) => {
			calls.push(args);
			if (args.length === 1) return [
				{ id: "older-run", status: "succeeded", pipelineId: "software-factory", startedAt: "2026-01-01T00:00:00Z" },
				{ id: "latest-run", status: "succeeded", pipelineId: "software-factory", startedAt: "2026-02-01T00:00:00Z" },
			];
			if (args[0] === "refine") return { id: "new-run", status: "running" };
			return { id: "new-run", status: "succeeded" };
		},
		ui({
			select: async (_prompt, options) => {
				expect(options[0]).toContain("latest-run");
				expect(options[0]).toContain("★");
				return options[0];
			},
			editor: async () => "Fix the remaining edge case",
		}),
		(text) => messages.push(text),
	);
	expect(result).toBe(true);
	expect(calls).toEqual([
		["status"],
		["refine", "--run", "latest-run", "--instruction", "Fix the remaining edge case"],
		["next", "--run", "new-run"],
		["status", "--run", "new-run"],
	]);
	expect(messages.join("\n")).toContain("Baton refinement started: new-run (from latest-run)");
});

test("documents command side effects in help and rejects malformed commands", async () => {
	const messages: string[] = [];
	expect(await manage("help", async () => [], ui(), (text) => messages.push(text))).toBe(true);
	expect(messages[0]).toContain("list [PAGE]");
	expect(messages[0]).toContain("ask for human decisions");
	await expect(manage("inspect", async () => [], ui(), () => {})).rejects.toThrow("Usage:");
});

test("cancelling the run picker or refinement editor never starts a run", async () => {
	const pickerCalls: string[][] = [];
	await manage("refine", async (args) => {
		pickerCalls.push(args);
		return args.length === 1 ? [{ id: "done", status: "succeeded" }] : { id: "new-run" };
	}, ui({ select: async () => undefined }), () => {});
	expect(pickerCalls).toEqual([["status"]]);

	const editorCalls: string[][] = [];
	await manage("refine done", async (args) => {
		editorCalls.push(args);
		return args.length === 1 ? [{ id: "done", status: "succeeded" }] : { id: "new-run" };
	}, ui({ editor: async () => undefined }), () => {});
	expect(editorCalls).toEqual([["status"]]);
});

test("refine rejects explicitly selected runs that are not completed", async () => {
	const calls: string[][] = [];
	await expect(manage("refine failed", async (args) => {
		calls.push(args);
		return [{ id: "failed", status: "failed" }];
	}, ui(), () => {})).rejects.toThrow("No completed work session with ID 'failed'");
	expect(calls).toEqual([["status"]]);
});

test("registered inspect command routes to work status", async () => {
	let handler: (args: string, ctx: any) => Promise<void> = async () => {};
	const calls: string[][] = [];
	const output: string[] = [];
	const pi = {
		on: () => () => {},
		registerCommand: (_name: string, options: { handler: typeof handler }) => { handler = options.handler; },
		exec: async (_command: string, args: string[]) => {
			calls.push(args);
			return { code: 0, killed: false, truncated: false, stderr: "", stdout: JSON.stringify({ id: "run-1", status: "running", task: "do not expose", configSnapshot: { secret: "hidden" }, steps: [{ stepId: "build", status: "succeeded", output: "x".repeat(5000) }] }) };
		},
		sendMessage: ({ content }: { content: string }) => { output.push(content); },
	} as unknown as ExtensionAPI;
	baton(pi);
	await handler("inspect run-1", {
		hasUI: true, cwd: "/tmp", ui: { setStatus() {}, notify() {} },
	} as any);
	expect(calls).toEqual([["run", "status", "--run", "run-1"]]);
	expect(output.join(" ")).toContain("run-1");
	expect(output.join(" ")).not.toContain("do not expose");
	expect(output.join(" ")).not.toContain("hidden");
	expect(output.join(" ").length).toBeLessThan(8000);
});

test("registered refine command starts the follow-up from the current Pi worktree", async () => {
	let handler: (args: string, ctx: any) => Promise<void> = async () => {};
	const calls: string[][] = [];
	const pi = {
		on: () => () => {},
		registerCommand: (_name: string, options: { handler: typeof handler }) => { handler = options.handler; },
		exec: async (_command: string, args: string[]) => {
			calls.push(args);
			const value = args[1] === "status"
				? [{ id: "old-run", status: "succeeded" }]
				: args[1] === "refine"
					? { id: "new-run", status: "running" }
					: { id: "new-run", status: "succeeded" };
			return { code: 0, killed: false, truncated: false, stderr: "", stdout: JSON.stringify(value) };
		},
		sendMessage: () => {},
	} as unknown as ExtensionAPI;
	baton(pi);
	await handler("refine old-run", {
		hasUI: true,
		cwd: "/tmp/worktree",
		ui: {
			select: async (_prompt: string, options: string[]) => options[0],
			editor: async () => "Check the CI failure and fix it",
			setStatus() {},
			notify() {},
		},
	} as any);
	expect(calls).toEqual([
		["run", "status"],
		["run", "refine", "--run", "old-run", "--instruction", "Check the CI failure and fix it"],
		["run", "next", "--run", "new-run"],
		["run", "status", "--run", "new-run"],
	]);
});

test("animates ordinary Pi agent turns and clears status when the turn ends", async () => {
	const handlers = new Map<string, (event: any, ctx: any) => Promise<void>>();
	const statuses: (string | undefined)[] = [];
	const pi = {
		on: (name: string, handler: (event: any, ctx: any) => Promise<void>) => { handlers.set(name, handler); },
		registerCommand: () => {},
	} as unknown as ExtensionAPI;
	baton(pi);
	const ctx = { ui: { setStatus: (_key: string, value?: string) => statuses.push(value) } };
	await handlers.get("agent_start")!({ type: "agent_start" }, ctx);
	await new Promise((resolve) => setTimeout(resolve, 220));
	await handlers.get("agent_end")!({ type: "agent_end", messages: [] }, ctx);
	expect(statuses[0]).toContain("Pi · working");
	expect(new Set(statuses.filter((status) => status?.includes("Pi · working"))).size).toBeGreaterThan(1);
	expect(statuses.at(-1)).toBeUndefined();
});

test("chooses a pipeline from the keyboard-selectable list", async () => {
	const calls: string[][] = [];
	const selected = await choosePipeline(
		async (args) => {
			calls.push(args);
			return ["factory", "review"];
		},
		ui({ select: async (_prompt, options) => options[1] }),
	);
	expect(calls).toEqual([["pipelines"]]);
	expect(selected).toBe("review");
});

test("pipeline selection cancellation and empty configuration do not select", async () => {
	const warnings: string[] = [];
	expect(
		await choosePipeline(async () => ["factory"], ui({ select: async () => undefined })),
	).toBeUndefined();
	expect(
		await choosePipeline(
			async () => [],
			ui({ notify: (message) => warnings.push(message) }),
		),
	).toBeUndefined();
	expect(warnings).toEqual(["Baton: no pipelines are configured"]);
});

test("surfaces pipeline listing errors", async () => {
	await expect(choosePipeline(async () => { throw new Error("invalid config"); }, ui())).rejects.toThrow("invalid config");
});

const human = {
	runId: "run",
	revision: 2,
	status: "waitingHuman",
	step: { id: "help", name: "Help", human: true },
	attempt: 3,
	allowedOutcomes: ["approved", "failed", "completed"],
	lastResult: { stepId: "build", attempt: 2, output: "Please approve" },
};

test("runs steps through CLI and shows the result", async () => {
	const commands: string[] = [];
	const messages: string[] = [];
	const statuses: (string | undefined)[] = [];
	let completed = false;
	await drive(
		"run",
		async (args) => {
			commands.push(args[0]);
			if (args[0] === "execute") {
				completed = true;
				return {};
			}
			return completed
				? {
						status: "succeeded",
						lastResult: { stepId: "build", attempt: 1, output: "Done" },
					}
				: {
						status: "running",
						step: { id: "build", name: "Build" },
						attempt: 1,
					};
		},
		ui({ setStatus: (_key, value) => statuses.push(value) }),
		(text) => messages.push(text),
	);
	expect(commands).toEqual(["next", "execute", "next", "next", "status"]);
	expect(messages.join("\n")).toContain("Baton run — RUNNING");
	expect(statuses).toContain("Baton · RUNNING · Build · attempt 1");
	expect(messages.join("\n")).toContain("Attempt: 1");
	expect(messages.join("\n")).toContain("Done");
});

test("shows token usage when a Baton run reaches its terminal state", async () => {
	const messages: string[] = [];
	let nextCalls = 0;
	await drive("run", async (args) => {
		if (args[0] === "next") {
			nextCalls++;
			return nextCalls === 1
				? { status: "running", step: { id: "build", name: "Build" }, attempt: 1 }
				: { status: "succeeded" };
		}
		if (args[0] === "execute") return {};
		if (args[0] === "status") {
			return {
				steps: [{
					stepId: "build", attempt: 1, status: "succeeded",
					usage: { inputTokens: 1200, outputTokens: 300, cacheReadTokens: 10, cacheWriteTokens: 0, estimatedCost: "0.02", currency: "USD", priceUnit: "perMillionTokens", coverage: "complete" },
				}],
			};
		}
		return {};
	}, ui(), (message) => messages.push(message));
	expect(messages.at(-1)).toContain("Tokens input/output/cache read/cache write: 1200 (complete) / 300 (complete) / 10 (complete) / 0 (complete)");
	expect(messages.at(-1)).toContain("Run cost: 0.02 USD");
});

test("polls fixed progress while execute is pending and stops after completion", async () => {
	const commands: string[] = [];
	const statuses: (string | undefined)[] = [];
	let done = false;
	await drive("run", async (args) => {
		commands.push(args[0]);
		if (args[0] === "execute") {
			await new Promise((resolve) => setTimeout(resolve, 1100));
			done = true;
			return {};
		}
		if (args[0] === "progress")
			return { activity: "Tool activity", step: "build", attempt: 1 };
		return done
			? { status: "succeeded", lastResult: { stepId: "build", attempt: 1, output: "Done" } }
			: { status: "running", step: { id: "build", name: "Build" }, attempt: 1 };
	}, ui({ setStatus: (_key, value) => statuses.push(value) }), () => {});
	expect(commands).toContain("progress");
	expect(statuses.some((status) => status?.endsWith("Baton · RUNNING · build · attempt 1 · Tool activity"))).toBe(true);
	const frames = statuses.filter((status) => status?.startsWith("⠋ ") || status?.startsWith("⠙ ") || status?.startsWith("⠹ ") || status?.startsWith("⠸ ") || status?.startsWith("⠼ ") || status?.startsWith("⠴ ") || status?.startsWith("⠦ ") || status?.startsWith("⠧ ") || status?.startsWith("⠇ ") || status?.startsWith("⠏ "));
	expect(new Set(frames.map((status) => status?.slice(0, 1))).size).toBeGreaterThan(1);
	expect(statuses.at(-1)).toBeUndefined();
});

test("poll failures do not replace execute results", async () => {
	const messages: string[] = [];
	let done = false;
	await drive("run", async (args) => {
		if (args[0] === "execute") {
			await new Promise((resolve) => setTimeout(resolve, 1100));
			done = true;
			return {};
		}
		if (args[0] === "progress") throw new Error("poll unavailable");
		return done
			? { status: "succeeded", lastResult: { stepId: "build", attempt: 1, output: "Done" } }
			: { status: "running", step: { id: "build", name: "Build" }, attempt: 1 };
	}, ui(), (message) => messages.push(message));
	expect(messages.join("\\n")).toContain("Done");
});

test("does not overlap polls and stops polling after execute completes", async () => {
	let done = false;
	let inFlight = 0;
	let maximumInFlight = 0;
	let progressCalls = 0;
	await drive("run", async (args) => {
		if (args[0] === "execute") {
			await new Promise((resolve) => setTimeout(resolve, 2500));
			done = true;
			return {};
		}
		if (args[0] === "progress") {
			progressCalls++;
			inFlight++;
			maximumInFlight = Math.max(maximumInFlight, inFlight);
			await new Promise((resolve) => setTimeout(resolve, 1300));
			inFlight--;
			return { activity: "Tool activity" };
		}
		return done
			? { status: "succeeded", lastResult: { stepId: "build", attempt: 1, output: "Done" } }
			: { status: "running", step: { id: "build", name: "Build" }, attempt: 1 };
	}, ui(), () => {});
	const completedPollCount = progressCalls;
	await new Promise((resolve) => setTimeout(resolve, 1100));
	expect(progressCalls).toBe(completedPollCount);
	expect(maximumInFlight).toBe(1);
});

test("polling does not hide a human pause returned after execute", async () => {
	const messages: string[] = [];
	let executed = false;
	await drive("run", async (args) => {
		if (args[0] === "execute") {
			await new Promise((resolve) => setTimeout(resolve, 1100));
			executed = true;
			return {};
		}
		if (args[0] === "progress") return { activity: "Runtime activity" };
		if (executed) return human;
		return { status: "running", step: { id: "build", name: "Build" }, attempt: 1 };
	}, ui(), (message) => messages.push(message));
	expect(messages.join("\\n")).toContain("Waiting for your decision");
});

test("clears polling when execute is interrupted", async () => {
	const statuses: (string | undefined)[] = [];
	let resolvePoll: (() => void) | undefined;
	await expect(drive("run", async (args) => {
		if (args[0] === "execute") {
			await new Promise((resolve) => setTimeout(resolve, 1100));
			throw new Error("execution interrupted");
		}
		if (args[0] === "progress")
			return new Promise((resolve) => { resolvePoll = () => resolve({ activity: "Runtime activity" }); });
		return { status: "running", step: { id: "build", name: "Build" }, attempt: 1 };
	}, ui({ setStatus: (_key, value) => statuses.push(value) }), () => {})).rejects.toThrow("execution interrupted");
	const callsAfterInterruption = statuses.length;
	resolvePoll?.();
	await new Promise((resolve) => setTimeout(resolve, 0));
	await new Promise((resolve) => setTimeout(resolve, 1100));
	expect(statuses.length).toBe(callsAfterInterruption);
	expect(statuses.at(-1)).toBeUndefined();
});

test("formats extension failures as Baton error feedback", async () => {
	let handler: (args: string, ctx: any) => Promise<void> = async () => {};
	const notices: string[] = [];
	const pi = {
		on: () => () => {},
		registerCommand: (_name: string, options: { handler: typeof handler }) => { handler = options.handler; },
		exec: async () => ({ code: 1, killed: false, truncated: false, stderr: "offline", stdout: "" }),
	} as unknown as ExtensionAPI;
	baton(pi);
	await handler("run-1", { hasUI: true, cwd: "/tmp", ui: { notify: (message: string) => notices.push(message), setStatus() {} } } as any);
	expect(notices[0]).toContain("Baton run-1 — ERROR");
	expect(notices[0]).toContain("offline");
});

test("makes a human handoff prominent with decisions, reason, and resume instructions", async () => {
	const messages: string[] = [];
	await drive("run-1", async () => ({ ...human, reviewPause: "Review loop: finding F-17 stayed open for 3 attempts" }), ui(), (text) => messages.push(text));
	expect(messages[0]).toContain("Waiting for your decision");
	expect(messages[0]).toContain("Reason: Review loop: finding F-17 stayed open for 3 attempts");
	expect(messages[0]).toContain("approved, failed, completed");
	expect(messages[0]).toContain("resume run-1");
});

test("pages long human handoffs on demand without flooding the terminal", async () => {
	const messages: string[] = [];
	const choices: string[] = [];
	const output = `${"A".repeat(7000)}${"B".repeat(7000)}${"C".repeat(7000)}`;
	await drive("run-1", async () => ({ ...human, lastResult: { ...human.lastResult!, output } }), ui({
		select: async (prompt, options) => {
			choices.push(prompt);
			return prompt.includes("handoff") ? options[0] : undefined;
		},
	}), (text) => messages.push(text));
	expect(messages).toHaveLength(4);
	expect(messages[0]).toContain("resume run-1");
	expect(messages[0].indexOf("resume run-1")).toBeLessThan(messages[0].indexOf("Prior handoff:"));
	expect(messages.slice(1)).toEqual(["A".repeat(7000), "B".repeat(7000), "C".repeat(7000)]);
	expect(messages.every((message) => message.length <= 8000)).toBe(true);
	expect(choices.filter((prompt) => prompt.includes("handoff"))).toHaveLength(2);
});

test("does not submit a human decision when selection is cancelled", async () => {
	const commands: string[] = [];
	await drive(
		"run",
		async (args) => {
			commands.push(args[0]);
			return human;
		},
		ui(),
		() => {},
	);
	expect(commands).toEqual(["next"]);
});

test("does not submit a decision when confirmation is declined", async () => {
	const commands: string[] = [];
	await drive(
		"run",
		async (args) => {
			commands.push(args[0]);
			return human;
		},
		ui({
			select: async () => "approved",
			editor: async () => "Proceed",
			confirm: async () => false,
		}),
		() => {},
	);
	expect(commands).toEqual(["next"]);
});

test("submits only the explicitly confirmed human decision", async () => {
	let submitted: unknown;
	let waiting = true;
	const messages: string[] = [];
	await drive(
		"run",
		async (args) => {
			if (args[0] === "next") return waiting ? human : { status: "succeeded" };
			if (args[0] === "respond") {
				submitted = JSON.parse(
					await readFile(args[args.indexOf("--result") + 1], "utf8"),
				);
				waiting = false;
				return {};
			}
			throw new Error("unexpected command");
		},
		ui({
			select: async () => "approved",
			editor: async () => "Proceed",
			confirm: async () => true,
		}),
		(text) => messages.push(text),
	);
	expect(submitted).toEqual({
		revision: 2,
		stepId: "help",
		attempt: 3,
		outcome: "approved",
		response: "Proceed",
	});
	expect(messages.join("\n")).toContain("Please approve");
});

test("clears the status when a CLI command fails", async () => {
	const statuses: (string | undefined)[] = [];
	await expect(
		drive(
			"run",
			async () => {
				throw new Error("offline");
			},
			ui({
				setStatus: (_key, value) => {
					statuses.push(value);
				},
			}),
			() => {},
		),
	).rejects.toThrow("offline");
	expect(statuses).toEqual([undefined]);
});

test("terminal run report includes steps, latest open findings, failures, and tolerates legacy data", async () => {
	for (const scenario of [
		{ status: "succeeded", stepStatus: "succeeded", handoff: { summary: "Ready", findings: [{ id: "F1", status: "open", description: "Fix it" }] }, expected: ["Last successful agent summary: Later", "build (repeated): completed · 12 ms", "Open findings:", "F2: Open finding"] },
		{ status: "failed", stepStatus: "failed", error: "compiler broke", handoff: undefined, expected: ["Failed step: build — compiler broke"] },
		{ status: "succeeded", stepStatus: "succeeded", handoff: undefined, expected: [] },
	]) {
		const messages: string[] = [];
		let call = 0;
		await drive("report-run", async (args) => {
			if (args[0] === "next") return ++call === 1 ? { status: "running", step: { id: "build", name: "Build" }, attempt: 1 } : { status: scenario.status };
			if (args[0] === "execute") return {};
			return { status: scenario.status, steps: [
				{ stepId: "build", status: scenario.stepStatus, outcome: "completed", durationMs: 12, error: scenario.error, structuredHandoff: scenario.handoff },
				...(scenario.handoff ? [{ stepId: "build", status: "succeeded", outcome: "completed", durationMs: 12, structuredHandoff: { summary: "Later", findings: [{ id: "F1", status: "resolved" }, { id: "F2", status: "open", description: "Open finding" }] } }] : []),
			] };
		}, ui(), (text) => messages.push(text));
		const terminal = messages.at(-1)!;
		for (const expected of scenario.expected) expect(terminal).toContain(expected);
		if (scenario.expected.includes("Open findings:")) expect(terminal).not.toContain("Fix it");
		if (!scenario.handoff) expect(terminal).not.toContain("Last successful agent summary");
		expect(terminal.length).toBeLessThanOrEqual(8000);
	}
});

test("reports persisted failures when execute rejects and uses terminal outcome diagnostics", async () => {
	const messages: string[] = [];
	const calls: string[][] = [];
	await drive("failed-run", async (args) => {
		calls.push(args);
		if (args[0] === "next") return { status: "running", step: { id: "check", name: "Check" }, attempt: 1 };
		if (args[0] === "execute") throw new Error("CLI rejected failed execution");
		return { status: "failed", steps: [{ stepId: "prior", agentId: "writer", status: "succeeded", outcome: "completed", durationMs: 7, usage: { inputTokens: 5 } }, { stepId: "check", status: "succeeded", outcome: "blocked", output: "exit status 2", durationMs: 7 }] };
	}, ui(), (text) => messages.push(text));
	expect(messages.at(-1)).toContain("Failed step: check — exit status 2");
	expect(messages.at(-1)).toContain("check: blocked · 7 ms");
	expect(messages.at(-1)).toContain("Duration: 14 ms (complete)");
	expect(messages.at(-1)).toContain("5 (partial)");
	expect(calls).toContainEqual(["status", "--run", "failed-run"]);
});

test("bounds completion details and chooses the latest successful agent output", async () => {
	const messages: string[] = [];
	await drive("long-run", async (args) => {
		if (args[0] === "next") return { status: "succeeded" };
		return { status: "succeeded", steps: [
			{ stepId: "agent", agentId: "writer", status: "succeeded", output: "Old summary" },
			{ stepId: "agent", agentId: "writer", status: "succeeded", output: "New summary " + "x".repeat(12000), durationMs: 1 },
			{ stepId: "shell", agentId: "", status: "succeeded", output: "shell done" },
			{ stepId: "review", status: "succeeded", structuredHandoff: { findings: Array.from({ length: 80 }, (_, i) => ({ id: `F${i}`, status: "open", description: "z".repeat(10000) })) } },
		] };
	}, ui(), (text) => messages.push(text));
	const terminal = messages.at(-1)!;
	expect(terminal.length).toBeLessThanOrEqual(8000);
	expect(terminal).toContain("New summary");
	expect(terminal).not.toContain("Old summary");
	expect(terminal).toContain("Steps:");
	expect(terminal).toContain("Open findings:");
});

test("does not mislabel a cancelled run with historical failed attempts", async () => {
	const messages: string[] = [];
	let next = 0;
	await drive("cancelled-run", async (args) => {
		if (args[0] === "next") return ++next === 1 ? { status: "running", step: { id: "retry", name: "Retry" }, attempt: 2 } : { status: "cancelled" };
		if (args[0] === "execute") return {};
		return { status: "cancelled", steps: [{ stepId: "retry", status: "failed", error: "historical failure", durationMs: 1 }] };
	}, ui(), (text) => messages.push(text));
	expect(messages.at(-1)).toContain("retry: failed · 1 ms");
	expect(messages.at(-1)).not.toContain("Failed step:");
});

test("includes all short steps and findings beyond former row caps", async () => {
	const messages: string[] = [];
	await drive("many-run", async (args) => {
		if (args[0] === "next") return { status: "succeeded" };
		return { status: "succeeded", steps: Array.from({ length: 22 }, (_, i) => ({
			stepId: `s${i}`, status: "succeeded", structuredHandoff: { findings: [{ id: `F${i}`, status: "open", description: "small" }] },
		})) };
	}, ui(), (text) => messages.push(text));
	for (const value of ["s0", "s21", "F0", "F21"]) expect(messages.at(-1)).toContain(value);
});

test("reserves an open finding and failure diagnostic amid dense step output", async () => {
	const messages: string[] = [];
	let next = 0;
	await drive("dense-failed", async (args) => {
		if (args[0] === "next") return ++next === 1 ? { status: "running", step: { id: "last", name: "Last" }, attempt: 1 } : { status: "failed" };
		if (args[0] === "execute") throw new Error("execution failed");
		return { status: "failed", steps: [
			...Array.from({ length: 50 }, (_, i) => ({ stepId: `step-${i}-${"x".repeat(90)}`, status: "succeeded", outcome: "completed", durationMs: 1 })),
			{ stepId: "last", status: "failed", error: "important failure diagnostic" },
			{ stepId: "finding", status: "succeeded", structuredHandoff: { findings: [{ id: "F-important", status: "open", description: "y".repeat(180) }] } },
		] };
	}, ui(), (text) => messages.push(text));
	const terminal = messages.at(-1)!;
	expect(terminal.length).toBeLessThanOrEqual(8000);
	expect(terminal).toContain("Open findings:");
	expect(terminal).toContain("F-important");
	expect(terminal).toContain("Failed step: last — important failure diagnostic");
});

test("reports Baton program status across dialogs, results, failures and read-only commands", async () => {
	const run = async (args: string, status: string, code = 0) => {
		let handler!: (args: string, ctx: any) => Promise<void>;
		const states: string[] = [];
		const pi = {
			on: () => {},
			registerCommand: (_name: string, options: { handler: typeof handler }) => { handler = options.handler; },
			exec: async (_command: string, [, command]: string[]) => ({
				code, killed: false, truncated: false, stderr: "offline",
				stdout: JSON.stringify(command === "pipelines" ? ["factory"] : { id: "run-1", status, steps: [] }),
			}),
			sendMessage: () => {},
		} as unknown as ExtensionAPI;
		baton(pi);
		await handler(args, { hasUI: true, cwd: "/tmp", ui: {
			setStatus() {}, notify() {},
			setWidget: (_key: string, factory?: (tui: any) => unknown) => {
				factory?.({ terminal: { setProgramStatus: ({ state }: { state: string }) => states.push(state) } });
			},
			editor: async () => { states.push("dialog"); return "Task"; },
			select: async (_prompt: string, options: string[]) => { states.push("dialog"); return options[0]; },
		} });
		return states;
	};
	expect(await run("", "succeeded")).toEqual(["working", "dialog", "working", "dialog", "working", "done"]);
	expect(await run("resume run-1", "failed")).toEqual(["working", "error"]);
	expect(await run("resume run-1", "cancelled")).toEqual(["working", "idle"]);
	expect(await run("resume run-1", "running", 1)).toEqual(["working", "error"]);
	expect(await run("inspect run-1", "succeeded")).toEqual([]);
});
