import assert from "node:assert/strict";
import test from "node:test";
import { get } from "svelte/store";
import { createTimersWorkspace } from "../src/domains/timers/application/createTimersWorkspace.js";
import type {
  StoredTimer,
  TimerApi,
  TimerDefinition,
} from "../src/domains/timers/model/types.js";
import {
  bindingDraft,
  bindingRequest,
  newBindingDraft,
} from "../src/domains/netfact/model/bindings.js";
import {
  newRuleDraft,
  ruleDraft,
  ruleRequest,
} from "../src/domains/netfact/model/rules.js";
import {
  defaultScheduleForm,
  definitionFromForm,
  scheduleToForm,
} from "../src/domains/schedules/model/scheduleForm.js";

const timer: StoredTimer = {
  id: "timer-1",
  name: "routes",
  cron_expression: "*/5 * * * *",
  timezone: "UTC",
  enabled: true,
  reference_count: 0,
  created_at: "2026-11-10T00:00:00Z",
  updated_at: "2026-11-10T00:00:00Z",
};
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}
function fixture(overrides: Partial<TimerApi> = {}) {
  let rows: StoredTimer[] = [];
  const requests: TimerDefinition[] = [];
  const api: TimerApi = {
    async list() {
      return rows;
    },
    async create(definition) {
      requests.push(definition);
      const result = { ...timer, ...definition };
      rows = [result];
      return result;
    },
    async update(id, definition) {
      requests.push(definition);
      const result = { ...timer, id, ...definition };
      rows = [result];
      return result;
    },
    async remove(id) {
      rows = [];
      return { id, changed: true };
    },
    async setEnabled(id, enabled) {
      const result = { ...timer, id, enabled };
      rows = [result];
      return result;
    },
    async preview() {
      return { next_runs: ["2026-11-11 00:00:00 UTC"] };
    },
    ...overrides,
  };
  return { workspace: createTimersWorkspace(api), requests };
}
test("timer workspace manages shared definitions and preserves a rejected editor", async () => {
  const { workspace, requests } = fixture();
  await workspace.setPageContext({ active: true });
  workspace.edit();
  workspace.patch({ name: "routes" });
  await workspace.preview();
  assert.equal(get(workspace.state).nextRuns.length, 1);
  await workspace.save();
  assert.equal(requests[0].name, "routes");
  assert.equal(get(workspace.state).editorOpen, false);
  workspace.edit(get(workspace.state).timers[0]);
  workspace.patch({ cron_expression: "0 * * * *" });
  await workspace.save();
  assert.equal(get(workspace.state).timers[0].cron_expression, "0 * * * *");
  await workspace.toggle(get(workspace.state).timers[0]);
  assert.equal(get(workspace.state).timers[0].enabled, false);
  await workspace.remove(get(workspace.state).timers[0]);
  assert.equal(get(workspace.state).timers.length, 0);
  workspace.destroy();
  const failed = fixture({
    async create() {
      throw new Error("invalid cron");
    },
  }).workspace;
  await failed.setPageContext({ active: true });
  failed.edit();
  failed.patch({ name: "keep" });
  await failed.save();
  assert.equal(get(failed.state).draft.name, "keep");
  assert.equal(get(failed.state).editorOpen, true);
  assert.equal(get(failed.state).error, "invalid cron");
  failed.destroy();
});
test("timer workspace discards responses from a previous page lifecycle", async () => {
  const pending = deferred<StoredTimer[]>();
  let calls = 0;
  const { workspace } = fixture({
    list: () =>
      ++calls === 1
        ? pending.promise
        : Promise.resolve([{ ...timer, name: "current" }]),
  });
  const first = workspace.setPageContext({ active: true });
  await workspace.setPageContext({ active: false });
  await workspace.setPageContext({ active: true });
  pending.resolve([{ ...timer, name: "stale" }]);
  await first;
  assert.equal(get(workspace.state).timers[0].name, "current");
  workspace.destroy();
});
test("late cron previews cannot overwrite a new timer draft", async () => {
  const pending = deferred<{ next_runs: string[] }>();
  const { workspace } = fixture({ preview: () => pending.promise });
  await workspace.setPageContext({ active: true });
  workspace.edit();
  const preview = workspace.preview();
  workspace.patch({ cron_expression: "1 * * * *" });
  pending.resolve({ next_runs: ["stale"] });
  await preview;
  assert.deepEqual(get(workspace.state).nextRuns, []);
  workspace.destroy();
});
test("device bindings, selector rules and ordinary tasks round-trip timer references", () => {
  const binding = bindingRequest("primary", {
    ...newBindingDraft(),
    connectionName: "edge",
    format: "huawei-vrp-running-config",
    timerId: timer.id,
  });
  assert.equal(binding.timer_id, timer.id);
  assert.equal(
    bindingDraft({
      ...binding,
      device_id: "edge",
      connection_id: "edge",
      profile: "huawei",
      command: null,
      mode: null,
    }).timerId,
    timer.id,
  );
  const rule = ruleRequest("primary", {
    ...newRuleDraft(),
    id: "east",
    groups: ["east"],
    timerId: timer.id,
  });
  assert.equal(
    ruleDraft({
      ...rule,
      matched_count: 1,
      effective_count: 1,
      conflict_count: 0,
    }).timerId,
    timer.id,
  );
  const task = definitionFromForm({
    ...defaultScheduleForm(),
    timerId: timer.id,
    name: "backup",
  });
  assert.equal(task.timer_id, timer.id);
  assert.equal(
    scheduleToForm({
      ...task,
      id: "task-1",
      next_run_at: null,
      last_run_at: null,
      created_at: "",
      updated_at: "",
    }).timerId,
    timer.id,
  );
  assert.equal(
    bindingRequest("primary", newBindingDraft()).timer_id,
    undefined,
  );
});
