import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';

const sourcePath = new URL('../src/runtime/pi_report_outcome.js', import.meta.url);
const source = (await readFile(sourcePath, 'utf8')).replace(
  'import { Type } from "typebox";',
  'const Type = { String: () => ({}), Number: () => ({}), Boolean: () => ({}), Literal: value => ({ const: value }), Union: values => ({ anyOf: values }), Optional: value => ({ ...value, optional: true }), Array: items => ({ items }), Object: value => value };',
);
const moduleUrl = `data:text/javascript;base64,${Buffer.from(source).toString('base64')}`;
const { default: registerExtension } = await import(moduleUrl);

async function fixture(t) {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'pi-outcome-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  process.env.BATON_PI_REPORT_OUTCOME_DESCRIPTION = 'Baton-owned report protocol';
  process.env.BATON_PI_ALLOWED_OUTCOMES = '["completed","blocked"]';
  process.env.BATON_PI_OUTCOME_FILE = path.join(dir, 'outcome.json');
  process.env.BATON_PI_HANDOFF_HISTORY_PATH = path.join(dir, 'history.json');
  await writeFile(process.env.BATON_PI_HANDOFF_HISTORY_PATH, JSON.stringify([{attempt: 7, stepId: 'build', report: {version: 1, summary: 'Ready'}}]));
  const tools = {};
  registerExtension({ registerTool: value => { tools[value.name] = value; } });
  return { tool: tools.report_outcome, historyTool: tools.get_structured_handoff, output: process.env.BATON_PI_OUTCOME_FILE };
}
const call = (tool, params) => tool.execute('call', { loop_complete: true, ...params });

test('report tool forwards payload untouched for Baton to validate', async t => {
  const { tool, output } = await fixture(t);
  assert.equal(tool.description, 'Baton-owned report protocol');
  assert.deepEqual(tool.parameters.outcome.anyOf, [
    { const: 'completed' },
    { const: 'blocked' },
  ]);
  const report = {
    loop_complete: true,
    outcome: 'blocked',
    summary: 'waiting',
    blocker_reason: ' missing access ',
    human_action: ' grant access ',
    structured_handoff: { version: 2, summary: 'not validated in Pi' },
  };
  await call(tool, report);
  assert.deepEqual(JSON.parse(await readFile(output, 'utf8')), report);
});

test('report tool accepts only one submission per agent turn', async t => {
  const { tool } = await fixture(t);
  await call(tool, { outcome: 'completed', summary: 'Ready' });
  await assert.rejects(call(tool, { outcome: 'completed', summary: 'Again' }), /already reported/);
});

test('report tool describes the structured handoff to the model', async t => {
  const { tool } = await fixture(t);
  const { structured_handoff: handoff } = tool.parameters;
  assert.ok(!handoff.optional && !handoff.summary.optional);
  assert.deepEqual(handoff.findings.items.status.anyOf.map(value => value.const), ['open', 'resolved', 'accepted']);
  assert.ok(handoff.verification.items.result);
});

test('report ends the turn only when Baton asks for it', async t => {
  for (const [value, expected] of [['1', true], ['0', false]]) {
    process.env.BATON_PI_TERMINATE_ON_REPORT = value;
    const { tool } = await fixture(t);
    const result = await call(tool, { outcome: 'completed', summary: 'Ready' });
    assert.equal(result.terminate, expected);
  }
  delete process.env.BATON_PI_TERMINATE_ON_REPORT;
});

test('managed agents can retrieve an omitted report by attempt', async t => {
  const { historyTool } = await fixture(t);
  const result = await historyTool.execute('call', { attempt: 7 });
  assert.match(result.content[0].text, /"stepId":"build"/);
  await assert.rejects(historyTool.execute('call', { attempt: 8 }), /No structured handoff/);
});
