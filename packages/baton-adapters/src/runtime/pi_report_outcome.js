import { Type } from "typebox";
import { readFileSync, writeFileSync } from "node:fs";

export default function (pi) {
  const allowed = JSON.parse(process.env.BATON_PI_ALLOWED_OUTCOMES);
  // Without configured outcomes the final answer is the handoff, so the turn must continue.
  const terminate = process.env.BATON_PI_TERMINATE_ON_REPORT === "1";
  let reported = false;
  pi.registerTool({
    name: "get_structured_handoff",
    label: "Retrieve structured handoff",
    description: "Retrieve a complete persisted structured report by producing attempt number, as listed in the bounded-context notice.",
    parameters: Type.Object({ attempt: Type.Number() }),
    async execute(_id, params) {
      if (!Number.isInteger(params.attempt) || params.attempt < 1) throw new Error("attempt must be a positive integer");
      const history = JSON.parse(readFileSync(process.env.BATON_PI_HANDOFF_HISTORY_PATH, "utf8"));
      const report = history.find(entry => entry.attempt === params.attempt);
      if (!report) throw new Error("No structured handoff exists for that attempt");
      return { content: [{ type: "text", text: JSON.stringify(report) }], details: {} };
    },
  });
  pi.registerTool({
    name: "report_outcome",
    label: "Report outcome",
    description: process.env.BATON_PI_REPORT_OUTCOME_DESCRIPTION,
    parameters: Type.Object({
      loop_complete: Type.Boolean({ description: "Whether your own work in this step is done, not whether the whole task is done" }),
      outcome: Type.Union(allowed.map(value => Type.Literal(value))),
      summary: Type.String(),
      blocker_reason: Type.Optional(Type.String()),
      human_action: Type.Optional(Type.String()),
      structured_handoff: Type.Object({
        summary: Type.String({ minLength: 1 }),
        findings: Type.Optional(Type.Array(Type.Object({
          id: Type.String({ minLength: 1, description: "Stable ID, unique within this report" }),
          status: Type.Union(["open", "resolved", "accepted"].map(value => Type.Literal(value))),
          description: Type.String({ minLength: 1 }),
        }))),
        verification: Type.Optional(Type.Array(Type.Object({
          description: Type.String({ minLength: 1 }),
          result: Type.String({ minLength: 1 }),
        }))),
        nextAction: Type.Optional(Type.String()),
      }),
    }),
    async execute(_id, params) {
      if (reported) throw new Error("An outcome was already reported");
      writeFileSync(process.env.BATON_PI_OUTCOME_FILE, JSON.stringify(params), { flag: "wx", mode: 0o600 });
      reported = true;
      return { content: [{ type: "text", text: "Report submitted to Baton." }], details: {}, terminate };
    },
  });
}
