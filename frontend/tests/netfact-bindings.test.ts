import assert from "node:assert/strict";
import test from "node:test";
import { get } from "svelte/store";
import { createNetfactWorkspace } from "../src/domains/netfact/index.js";
import type {
  NetfactApi,
  NetfactBinding,
  NetfactBindingRequest,
  NetfactSink,
  NetfactRule,
  NetfactRuleRequest,
  NetfactRulePreview,
} from "../src/domains/netfact/index.js";
import {
  disableNetfactBinding,
  upsertNetfactBinding,
} from "../src/api/client.js";
import {
  filterBindings,
  netfactOverview,
  queuePercentage,
} from "../src/domains/netfact/model/overview.js";
import {
  formatNetfactBytes,
  formatNetfactTime,
} from "../src/domains/netfact/presentation/netfactPresentation.js";
import {
  newRuleDraft,
  ruleRequest,
} from "../src/domains/netfact/model/rules.js";
import {
  listNetfactRules,
  upsertNetfactRule,
  disableNetfactRule,
  previewNetfactRule,
} from "../src/api/client.js";
import type { NetfactNormalizerCatalog } from "../src/domains/netfact/model/normalizers.js";
import {
  normalizerOptions,
  normalizerOptionLabel,
} from "../src/domains/netfact/model/normalizerOptions.js";

const sink: NetfactSink = {
  id: "primary",
  endpoint: "http://127.0.0.1:50051",
  space_id: "east",
  auth: { mode: "none", agent_id: "test" },
  ca_file: null,
  server_name: null,
  allow_insecure: true,
  create_space: false,
  enabled: true,
  max_pending_reports: 10000,
  max_pending_bytes: 67108864,
};

function binding(request: NetfactBindingRequest): NetfactBinding {
  return {
    ...request,
    device_id: request.device_id || request.connection_name,
    connection_id: request.connection_id || request.connection_name,
    profile: "cisco_ios",
    command: "show running-config",
    mode: "Enable",
  };
}

function fixture(overrides: Partial<NetfactApi> = {}) {
  let entries: NetfactBinding[] = [];
  const saved: NetfactBindingRequest[] = [];
  const api: NetfactApi = {
    async listTimers() {
      return [];
    },
    async collect() {
      return [{ id: 1, sink_id: "primary" }];
    },
    async listNormalizers() {
      return {
        normalizers: [
          {
            id: "builtin.cisco-ios",
            version: "1",
            textfsm: null,
            script: "fn normalize(input) { #{data: input.rows} }",
            complete: true,
          },
        ],
        bindings: [
          {
            profile: "cisco_ios",
            format: "cisco-ios-running-config",
            normalizer_id: "builtin.cisco-ios",
            version: "1",
          },
          {
            profile: "cisco_ios",
            format: "vendor-raw",
            normalizer_id: "builtin.cisco-ios",
            version: "1",
          },
        ],
      };
    },
    async listSinks() {
      return [sink];
    },
    async listBindings() {
      return entries;
    },
    async listStatus() {
      return [];
    },
    async listDeliveries() {
      return [];
    },
    async retryDelivery(id) {
      return {
        id,
        sink_id: "primary",
        device_id: "edge",
        snapshot_id: "snapshot-1",
        report_id: null,
        sequence: null,
        receipt_id: null,
        state: "captured",
        attempts: 0,
        reason: null,
        state_seq: null,
        disposition: null,
        created_at_ms: 1,
        updated_at_ms: 1,
      };
    },
    async discardDelivery(id) {
      return {
        id,
        sink_id: "primary",
        device_id: "edge",
        snapshot_id: "snapshot-1",
        report_id: null,
        sequence: null,
        receipt_id: null,
        state: "rejected",
        attempts: 0,
        reason: "OPERATOR_DISCARDED: tested",
        state_seq: null,
        disposition: null,
        created_at_ms: 1,
        updated_at_ms: 1,
      };
    },
    async listConnections() {
      return [{ name: "edge", enabled: true, profile: "cisco_ios" }];
    },
    async upsertBinding(request) {
      saved.push(request);
      const result = binding(request);
      entries = [result];
      return result;
    },
    async disableBinding() {
      entries = entries.map((entry) => ({ ...entry, enabled: false }));
      return { ok: true };
    },
    async listRules() {
      return [];
    },
    async listSelectorOptions() {
      return { groups: ["east"], labels: ["prod"] };
    },
    async inheritBinding() {
      entries = [];
      return { ok: true };
    },
    async upsertRule(request) {
      return {
        ...request,
        matched_count: 2,
        effective_count: 2,
        conflict_count: 0,
      };
    },
    async disableRule() {
      return { ok: true };
    },
    async previewRule() {
      return {
        matched_count: 2,
        effective_count: 2,
        conflict_count: 0,
        devices: [],
      };
    },
    ...overrides,
  };
  return { workspace: createNetfactWorkspace(api), saved, api };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

test("delivery recovery scopes blocked reports to the current sink and refreshes after success", async () => {
  const { api } = fixture();
  const blocked = {
    ...(await api.retryDelivery(42)),
    state: "blocked" as const,
  };
  let pending = true;
  const reasons: string[] = [];
  const { workspace } = fixture({
    async listDeliveries(sinkId) {
      assert.equal(sinkId, sink.id);
      return pending
        ? [
            blocked,
            { ...blocked, id: 43, sink_id: "other" },
            await api.retryDelivery(44),
          ]
        : [];
    },
    async retryDelivery() {
      throw new Error("already retried");
    },
    async discardDelivery(id, reason) {
      reasons.push(reason);
      pending = false;
      return api.discardDelivery(id, reason);
    },
  });
  await workspace.setPageContext({ active: true });
  assert.deepEqual(get(workspace.state).deliveries, [blocked]);
  await workspace.retryDelivery(42);
  assert.equal(get(workspace.state).error, "already retried");
  await workspace.discardDelivery(42, "  ");
  await workspace.discardDelivery(43, "other");
  await Promise.all([
    workspace.discardDelivery(42, " expired "),
    workspace.discardDelivery(42, "duplicate"),
  ]);
  assert.deepEqual(reasons, ["expired"]);
  assert.deepEqual(get(workspace.state).deliveries, []);
  assert.equal(get(workspace.state).messageKey, "netfactDeliveryDiscarded");
});

test("leaving the page ignores late delivery recovery results", async () => {
  const { api } = fixture();
  const result = deferred<Awaited<ReturnType<NetfactApi["retryDelivery"]>>>();
  const { workspace } = fixture({
    async listDeliveries() {
      return [{ ...(await api.retryDelivery(42)), state: "blocked" }];
    },
    retryDelivery() {
      return result.promise;
    },
  });
  await workspace.setPageContext({ active: true });
  const operation = workspace.retryDelivery(42);
  await workspace.setPageContext({ active: false });
  result.resolve(await api.retryDelivery(42));
  await operation;
  assert.equal(get(workspace.state).saving, false);
  assert.equal(get(workspace.state).messageKey, "");
});

test("binding workspace creates, edits, disables and re-enables using the startup sink", async () => {
  const { workspace, saved } = fixture();
  assert.deepEqual(get(workspace.state).sinks, []);
  await workspace.setPageContext({ active: true });
  workspace.updateDraft({
    format: "cisco-ios-running-config",
    connectionName: "edge",
    deviceId: " device-1 ",
  });
  await workspace.save();
  assert.equal(saved[0].sink_id, "primary");
  assert.equal(saved[0].kind, "running");
  assert.equal(saved[0].connection_id, null);
  assert.equal(saved[0].device_id, "device-1");
  assert.equal(get(workspace.state).bindings[0].command, "show running-config");
  assert.equal(get(workspace.state).draft.connectionName, "");
  workspace.edit(get(workspace.state).bindings[0]);
  workspace.updateDraft({
    deviceId: "device-2",
    format: "vendor-raw",
  });
  await workspace.save();
  assert.equal(saved[1].format, "vendor-raw");
  await workspace.disable(get(workspace.state).bindings[0]);
  assert.equal(get(workspace.state).bindings[0].enabled, false);
  workspace.edit(get(workspace.state).bindings[0]);
  await workspace.save();
  assert.equal(get(workspace.state).bindings[0].enabled, true);
  workspace.edit(get(workspace.state).bindings[0]);
  await workspace.inherit();
  assert.equal(get(workspace.state).bindings.length, 0);
  assert.equal(get(workspace.state).editorOpen, false);
  workspace.destroy();
});

test("unconfigured targets cannot create bindings and failures preserve the form", async () => {
  const unconfigured = fixture({
    async listSinks() {
      return [];
    },
  });
  await unconfigured.workspace.setPageContext({ active: true });
  unconfigured.workspace.updateDraft({
    connectionName: "edge",
    deviceId: "device-1",
  });
  await unconfigured.workspace.save();
  assert.equal(unconfigured.saved.length, 0);
  const { workspace } = fixture({
    async upsertBinding() {
      throw new Error("device already bound");
    },
  });
  await workspace.setPageContext({ active: true });
  workspace.updateDraft({
    format: "cisco-ios-running-config",
    connectionName: "edge",
    deviceId: "device-1",
  });
  await workspace.save();
  assert.equal(get(workspace.state).error, "device already bound");
  assert.equal(get(workspace.state).draft.deviceId, "device-1");
  assert.equal(get(workspace.state).saving, false);
});

test("binding without a device ID lets the server use the device name and clearing an override restores it", async () => {
  const { workspace, saved } = fixture();
  await workspace.setPageContext({ active: true });
  for (const deviceId of ["", " \t "]) {
    workspace.openCreate();
    workspace.updateDraft({
      connectionName: "edge",
      format: "cisco-ios-running-config",
      deviceId,
    });
    await workspace.save();
    assert.equal(saved.at(-1)?.device_id, null);
    assert.equal(get(workspace.state).bindings[0].device_id, "edge");
    assert.equal(get(workspace.state).editorOpen, false);
  }
  workspace.edit(get(workspace.state).bindings[0]);
  workspace.updateDraft({ deviceId: "custom-edge" });
  await workspace.save();
  assert.equal(get(workspace.state).bindings[0].device_id, "custom-edge");
  workspace.edit(get(workspace.state).bindings[0]);
  workspace.updateDraft({ deviceId: "" });
  await workspace.save();
  assert.equal(saved.at(-1)?.device_id, null);
  assert.equal(get(workspace.state).bindings[0].device_id, "edge");
});

test("newer refreshes win and loads from an inactive page cannot overwrite state", async () => {
  const old = deferred<NetfactBinding[]>();
  let calls = 0;
  const current = binding({
    sink_id: "primary",
    connection_name: "edge",
    device_id: "new",
    format: "cisco-ios-running-config",
    kind: "running",
    enabled: true,
  });
  const { workspace } = fixture({
    listBindings() {
      return ++calls === 1 ? old.promise : Promise.resolve([current]);
    },
  });
  const initial = workspace.setPageContext({ active: true });
  await workspace.refresh();
  old.resolve([]);
  await initial;
  assert.equal(get(workspace.state).bindings[0].device_id, "new");

  const late = deferred<NetfactSink[]>();
  const other = fixture({ listSinks: () => late.promise });
  const loading = other.workspace.setPageContext({ active: true });
  other.workspace.destroy();
  late.resolve([sink]);
  await loading;
  assert.deepEqual(get(other.workspace.state).sinks, []);
  assert.equal(get(other.workspace.state).loading, false);
});

test("a pending save is submitted once and cannot clear a newer page's draft", async () => {
  const pending = deferred<NetfactBinding>();
  let calls = 0;
  const { workspace } = fixture({
    upsertBinding() {
      calls += 1;
      return pending.promise;
    },
  });
  await workspace.setPageContext({ active: true });
  workspace.updateDraft({
    format: "cisco-ios-running-config",
    connectionName: "edge",
    deviceId: "old",
  });
  const saving = workspace.save();
  await workspace.save();
  assert.equal(calls, 1);
  workspace.destroy();
  await workspace.setPageContext({ active: true });
  workspace.updateDraft({ deviceId: "new" });
  pending.resolve(
    binding({
      sink_id: "primary",
      connection_name: "edge",
      device_id: "old",
      format: "cisco-ios-running-config",
      kind: "running",
      enabled: true,
    }),
  );
  await saving;
  assert.equal(get(workspace.state).draft.deviceId, "new");
});

test("binding API adapters preserve the request bodies and use existing endpoints", async (t) => {
  const calls: Array<{ path: string; method: string; body: object }> = [];
  t.mock.method(
    globalThis,
    "fetch",
    async (input: string, init: RequestInit) => {
      calls.push({
        path: input,
        method: init.method || "GET",
        body: JSON.parse(String(init.body)),
      });
      return Response.json({ ok: true });
    },
  );
  const request: NetfactBindingRequest = {
    sink_id: "primary",
    connection_name: "edge",
    device_id: "device-1",
    format: "vendor-raw",
    kind: "running",
    connection_id: null,
    enabled: true,
  };
  await upsertNetfactBinding(request);
  const key = { sink_id: "primary", connection_name: "edge", kind: "running" };
  await disableNetfactBinding(key);
  assert.deepEqual(calls, [
    { path: "/api/netfact/bindings", method: "POST", body: request },
    { path: "/api/netfact/bindings", method: "DELETE", body: key },
  ]);
});

test("editor opens for create and edit, closes after save and retains failed drafts", async () => {
  const { workspace } = fixture();
  workspace.openCreate();
  assert.equal(get(workspace.state).editorOpen, false);
  await workspace.setPageContext({ active: true });
  workspace.openCreate();
  assert.equal(get(workspace.state).editorOpen, true);
  workspace.updateDraft({
    format: "cisco-ios-running-config",
    connectionName: "edge",
    deviceId: "device-1",
  });
  await workspace.save();
  assert.equal(get(workspace.state).editorOpen, false);
  workspace.edit(get(workspace.state).bindings[0]);
  assert.equal(get(workspace.state).editorOpen, true);
  assert.equal(get(workspace.state).editing, true);
  workspace.setEditorOpen(false);
  assert.equal(get(workspace.state).editorOpen, false);
  workspace.openCreate();
  assert.equal(get(workspace.state).draft.deviceId, "");
  await workspace.setPageContext({ active: false });
  assert.equal(get(workspace.state).editorOpen, false);

  const failed = fixture({
    async upsertBinding() {
      throw new Error("duplicate device");
    },
  }).workspace;
  await failed.setPageContext({ active: true });
  failed.openCreate();
  failed.updateDraft({
    format: "cisco-ios-running-config",
    connectionName: "edge",
    deviceId: "taken",
  });
  await failed.save();
  assert.equal(get(failed.state).editorOpen, true);
  assert.equal(get(failed.state).draft.deviceId, "taken");
});

test("saving keeps the editor open until the mutation finishes", async () => {
  const pending = deferred<NetfactBinding>();
  const { workspace } = fixture({ upsertBinding: () => pending.promise });
  await workspace.setPageContext({ active: true });
  workspace.openCreate();
  workspace.updateDraft({
    format: "cisco-ios-running-config",
    connectionName: "edge",
    deviceId: "device-1",
  });
  const saving = workspace.save();
  workspace.setEditorOpen(false);
  assert.equal(get(workspace.state).editorOpen, true);
  pending.resolve(
    binding({
      sink_id: "primary",
      connection_name: "edge",
      device_id: "device-1",
      format: "cisco-ios-running-config",
      kind: "running",
      enabled: true,
    }),
  );
  await saving;
  assert.equal(get(workspace.state).editorOpen, false);
});

test("binding search combines identity, profile and format with enabled filters", () => {
  const enabled = binding({
    sink_id: "primary",
    connection_name: "核心交换机",
    device_id: "CORE-01",
    format: "vendor-raw",
    kind: "running",
    enabled: true,
  });
  const disabled = { ...enabled, device_id: "core-02", enabled: false };
  assert.deepEqual(filterBindings([enabled, disabled], " core-01 ", "all"), [
    enabled,
  ]);
  assert.deepEqual(filterBindings([enabled, disabled], "核心", "enabled"), [
    enabled,
  ]);
  assert.deepEqual(
    filterBindings([enabled, disabled], "CISCO_IOS", "disabled"),
    [disabled],
  );
  assert.deepEqual(filterBindings([enabled, disabled], "vendor-raw", "all"), [
    enabled,
    disabled,
  ]);
  assert.deepEqual(filterBindings([enabled, disabled], "missing", "all"), []);
});

test("overview selects the current sink, preserves historical bindings and bounds capacity", async () => {
  const { workspace } = fixture({
    async listStatus() {
      return [
        {
          sink_id: "historical",
          session_id: "old",
          agent_id: "other",
          pending_reports: 100,
          pending_bytes: 0,
          oldest_pending_at_ms: null,
          last_ack_at_ms: null,
          last_published_at_ms: null,
          reason: "UNAVAILABLE",
        },
        {
          sink_id: "primary",
          session_id: "current",
          agent_id: "test",
          pending_reports: 5,
          pending_bytes: 1024,
          oldest_pending_at_ms: null,
          last_ack_at_ms: null,
          last_published_at_ms: null,
          reason: null,
        },
      ];
    },
  });
  assert.equal(netfactOverview(get(workspace.state)).health, "loading");
  await workspace.setPageContext({ active: true });
  workspace.updateDraft({
    format: "cisco-ios-running-config",
    connectionName: "edge",
    deviceId: "device-1",
  });
  await workspace.save();
  const state = get(workspace.state);
  state.bindings.push({
    ...state.bindings[0],
    sink_id: "historical",
    device_id: "old",
  });
  const overview = netfactOverview(state);
  assert.equal(overview.health, "registered");
  assert.equal(overview.total, 1);
  assert.equal(overview.enabled, 1);
  assert.equal(overview.filteredBindings.length, 2);
  assert.equal(overview.status?.pending_reports, 5);
  assert.equal(netfactOverview({ ...state, statuses: [] }).health, "waiting");
  assert.equal(netfactOverview({ ...state, sinks: [] }).health, "unconfigured");
  assert.equal(queuePercentage(200, 100), 100);
  assert.equal(queuePercentage(-10, 100), 0);
  assert.equal(queuePercentage(10, 0), 0);
  assert.equal(queuePercentage(25, 100), 25);
  assert.ok(state.refreshedAt !== null);
});

test("readable queue and timestamp values preserve unavailable states", () => {
  assert.equal(formatNetfactBytes(0), "0 B");
  assert.equal(formatNetfactBytes(1024), "1 KiB");
  assert.equal(formatNetfactBytes(1536 * 1024), "1.5 MiB");
  assert.equal(formatNetfactTime(null, "en"), "—");
  assert.equal(formatNetfactTime(Number.NaN, "zh"), "—");
  assert.notEqual(formatNetfactTime(0, "en"), "—");
});

test("rule workspace preserves selectors through preview, save, edit and disable", async () => {
  let rules: NetfactRule[] = [];
  const saved: NetfactRuleRequest[] = [];
  const { workspace } = fixture({
    async listRules() {
      return rules;
    },
    async upsertRule(request) {
      saved.push(request);
      const result = {
        ...request,
        matched_count: 4,
        effective_count: 3,
        conflict_count: 0,
      };
      rules = [result];
      return result;
    },
    async disableRule() {
      rules = rules.map((rule) => ({
        ...rule,
        enabled: false,
        effective_count: 0,
      }));
      return { ok: true };
    },
  });
  await workspace.setPageContext({ active: true });
  workspace.openCreateRule();
  workspace.updateRuleDraft({
    format: "cisco-ios-running-config",
    id: " east-cisco ",
    groups: ["east", "east"],
    labels: ["prod"],
    vendorRegex: "(?i)^cisco$",
    modelRegex: "^C9300",
    versionRegex: String.raw`^17\.9\.`,
  });
  await workspace.previewRule();
  assert.equal(get(workspace.state).rulePreview?.effective_count, 2);
  await workspace.saveRule();
  assert.equal(saved[0].sink_id, "primary");
  assert.equal(saved[0].id, "east-cisco");
  assert.deepEqual(saved[0].selector.groups, ["east"]);
  assert.equal(saved[0].selector.version_regex, String.raw`^17\.9\.`);
  assert.equal(get(workspace.state).ruleEditorOpen, false);
  assert.equal(netfactOverview(get(workspace.state)).enabled, 3);
  workspace.editRule(rules[0]);
  assert.equal(get(workspace.state).ruleDraft.modelRegex, "^C9300");
  await workspace.disableRule(rules[0]);
  assert.equal(get(workspace.state).rules[0].enabled, false);
  workspace.destroy();
});

test("rule previews discard stale responses after editing, closing or leaving the page", async () => {
  const pending = deferred<NetfactRulePreview>();
  const { workspace } = fixture({ previewRule: () => pending.promise });
  await workspace.setPageContext({ active: true });
  workspace.openCreateRule();
  workspace.updateRuleDraft({
    format: "cisco-ios-running-config",
    id: "east",
    groups: ["east"],
  });
  const preview = workspace.previewRule();
  workspace.updateRuleDraft({ groups: ["west"] });
  pending.resolve({
    matched_count: 5,
    effective_count: 5,
    conflict_count: 0,
    devices: [],
  });
  await preview;
  assert.equal(get(workspace.state).rulePreview, null);
  assert.equal(get(workspace.state).previewing, false);
  const closing = workspace.previewRule();
  workspace.setRuleEditorOpen(false);
  await closing;
  assert.equal(get(workspace.state).rulePreview, null);
  workspace.openCreateRule();
  workspace.updateRuleDraft({
    format: "cisco-ios-running-config",
    id: "east",
    groups: ["east"],
  });
  const leaving = workspace.previewRule();
  workspace.destroy();
  await leaving;
  assert.equal(get(workspace.state).rulePreview, null);
});

test("rule validation and rejected saves retain the draft and open editor", async () => {
  let called = false;
  const { workspace } = fixture({
    async upsertRule() {
      called = true;
      throw new Error("overlapping rules");
    },
  });
  await workspace.setPageContext({ active: true });
  workspace.openCreateRule();
  workspace.updateRuleDraft({ format: "cisco-ios-running-config", id: "east" });
  await workspace.saveRule();
  assert.equal(called, false);
  workspace.updateRuleDraft({ vendorRegex: "(?i)cisco" });
  await workspace.saveRule();
  assert.equal(called, true);
  assert.equal(get(workspace.state).error, "overlapping rules");
  assert.equal(get(workspace.state).ruleEditorOpen, true);
  assert.equal(get(workspace.state).ruleDraft.vendorRegex, "(?i)cisco");
  assert.equal(
    ruleRequest("primary", newRuleDraft()).selector.vendor_regex,
    null,
  );
});

test("rule API adapters use the same persisted rule and preview contracts", async (t) => {
  const calls: Array<{ path: string; method: string; body: object | null }> =
    [];
  t.mock.method(
    globalThis,
    "fetch",
    async (input: string, init: RequestInit) => {
      calls.push({
        path: input,
        method: init.method || "GET",
        body: init.body ? JSON.parse(String(init.body)) : null,
      });
      return Response.json({ ok: true });
    },
  );
  const request = ruleRequest("primary", {
    ...newRuleDraft(),
    id: "east",
    groups: ["east"],
  });
  await listNetfactRules();
  await upsertNetfactRule(request);
  await previewNetfactRule(request);
  const key = { sink_id: "primary", id: "east" };
  await disableNetfactRule(key);
  assert.deepEqual(calls, [
    { path: "/api/netfact/binding-rules", method: "GET", body: null },
    { path: "/api/netfact/binding-rules", method: "POST", body: request },
    {
      path: "/api/netfact/binding-rules/preview",
      method: "POST",
      body: request,
    },
    { path: "/api/netfact/binding-rules", method: "DELETE", body: key },
  ]);
});

const catalog: NetfactNormalizerCatalog = {
  normalizers: [
    {
      id: "builtin.cisco-ios",
      version: "1",
      script: "cisco",
      textfsm: null,
      complete: true,
    },
    {
      id: "builtin.huawei-vrp",
      version: "1",
      script: "huawei",
      textfsm: null,
      complete: true,
    },
    {
      id: "custom.huawei",
      version: "2",
      script: "custom",
      textfsm: null,
      complete: true,
    },
    {
      id: "custom.unbound",
      version: "1",
      script: "unbound",
      textfsm: null,
      complete: false,
    },
  ],
  bindings: [
    {
      profile: "cisco_ios",
      format: "running",
      normalizer_id: "builtin.cisco-ios",
      version: "1",
    },
    {
      profile: "huawei",
      format: "running",
      normalizer_id: "builtin.huawei-vrp",
      version: "1",
    },
    {
      profile: "huawei",
      format: "huawei-custom",
      normalizer_id: "custom.huawei",
      version: "2",
    },
    {
      profile: "huawei",
      format: "missing-version",
      normalizer_id: "custom.huawei",
      version: "3",
    },
  ],
};

test("normalizer choices use effective installed versions, filter profiles and group shared formats", () => {
  const cisco = normalizerOptions(catalog, "cisco_ios");
  assert.deepEqual(
    cisco.map((value) => value.format),
    ["running"],
  );
  assert.equal(
    normalizerOptionLabel(cisco[0]),
    "builtin.cisco-ios@1 (cisco_ios)",
  );
  const huawei = normalizerOptions(catalog, "huawei");
  assert.deepEqual(
    huawei.map((value) => value.format),
    ["huawei-custom", "running"],
  );
  assert.equal(normalizerOptionLabel(huawei[0]), "custom.huawei@2 (huawei)");
  assert.deepEqual(normalizerOptions(catalog, "fortinet"), []);
  const automatic = normalizerOptions(catalog, "autodetect");
  assert.deepEqual(automatic, normalizerOptions(catalog, null));
  assert.equal(
    automatic.find((value) => value.format === "running")?.bindings.length,
    2,
  );
  assert.equal(
    automatic.some((value) => value.format === "missing-version"),
    false,
  );
});

test("changing devices clears incompatible choices and only saves compatible normalizers", async () => {
  const { workspace, saved } = fixture({
    async listNormalizers() {
      return catalog;
    },
    async listConnections() {
      return [
        { name: "edge", enabled: true, profile: "huawei" },
        { name: "cisco", enabled: true, profile: "cisco_ios" },
      ];
    },
  });
  await workspace.setPageContext({ active: true });
  workspace.openCreate();
  assert.equal(get(workspace.state).draft.format, "");
  workspace.updateDraft({
    connectionName: "edge",
    deviceId: "huawei",
    format: "huawei-custom",
  });
  await workspace.save();
  assert.equal(saved[0].format, "huawei-custom");
  workspace.openCreate();
  workspace.updateDraft({
    connectionName: "edge",
    deviceId: "device",
    format: "huawei-custom",
  });
  workspace.updateDraft({ connectionName: "cisco" });
  assert.equal(get(workspace.state).draft.format, "");
  workspace.updateDraft({ format: "huawei-custom" });
  await workspace.save();
  assert.equal(saved.length, 1);
  assert.ok(get(workspace.state).error);
  assert.equal(get(workspace.state).editorOpen, true);
  workspace.updateDraft({ format: "running" });
  await workspace.save();
  assert.equal(saved.length, 2);
  assert.equal(saved[1].format, "running");
});

test("unavailable formats remain visible in edited drafts and cannot save or preview", async () => {
  let previews = 0;
  let ruleSaves = 0;
  const { workspace, saved } = fixture({
    async listNormalizers() {
      return catalog;
    },
    async previewRule() {
      previews += 1;
      return {
        matched_count: 0,
        effective_count: 0,
        conflict_count: 0,
        devices: [],
      };
    },
    async upsertRule(request) {
      ruleSaves += 1;
      return {
        ...request,
        matched_count: 0,
        effective_count: 0,
        conflict_count: 0,
      };
    },
  });
  await workspace.setPageContext({ active: true });
  workspace.edit(
    binding({
      sink_id: "primary",
      connection_name: "edge",
      device_id: "old",
      format: "unknown-format",
      enabled: true,
      kind: "running",
    }),
  );
  await workspace.save();
  assert.equal(saved.length, 0);
  assert.equal(get(workspace.state).draft.format, "unknown-format");
  workspace.openCreateRule();
  workspace.updateRuleDraft({
    id: "east",
    groups: ["east"],
    format: "unknown-format",
  });
  await workspace.previewRule();
  await workspace.saveRule();
  assert.equal(previews, 0);
  assert.equal(ruleSaves, 0);
  assert.equal(get(workspace.state).ruleDraft.format, "unknown-format");
  assert.ok(get(workspace.state).previewError);
});

test("refreshing normalizer choices discards stale catalog responses", async () => {
  const old = deferred<NetfactNormalizerCatalog>();
  let calls = 0;
  const { workspace } = fixture({
    listNormalizers() {
      return ++calls === 1 ? old.promise : Promise.resolve(catalog);
    },
  });
  const initial = workspace.setPageContext({ active: true });
  await workspace.refresh();
  old.resolve({ normalizers: [], bindings: [] });
  await initial;
  assert.deepEqual(get(workspace.state).normalizers, catalog);
  workspace.destroy();
});

test("dataset binding derives identity from the normalizer and preserves actions", async () => {
  const calls: string[] = [];
  const { workspace, saved } = fixture({
    async listNormalizers() {
      return {
        normalizers: [
          {
            id: "vendor.routes",
            version: "1",
            dataset_id: "routing.ipv4",
            textfsm: null,
            script: "fn normalize(input) { #{data: input.rows} }",
            complete: true,
          },
        ],
        bindings: [
          {
            profile: "cisco_ios",
            format: "vendor-raw",
            normalizer_id: "vendor.routes",
            version: "1",
          },
        ],
      };
    },
    async collect(request) {
      calls.push(request.kind);
      return [{ id: 42, sink_id: request.sink_id }];
    },
  });
  await workspace.setPageContext({ active: true });
  workspace.updateDraft({
    connectionName: "edge",
    format: "vendor-raw",
    kind: "route",
  });
  await workspace.save();
  assert.equal(saved[0].kind, "route");
  assert.equal("dataset" in saved[0], false);
  const entry = binding(saved[0]);
  workspace.edit(entry);
  assert.equal(get(workspace.state).draft.kind, "route");
  assert.equal("scope" in get(workspace.state).draft, false);
  await workspace.collect(entry);
  assert.deepEqual(calls, ["route"]);
  assert.equal(get(workspace.state).messageKey, "netfactCollectionQueued");
  workspace.destroy();
});

test("configuration normalizers cannot be used for dataset collections", async () => {
  const { workspace, saved } = fixture();
  await workspace.setPageContext({ active: true });
  workspace.updateDraft({
    connectionName: "edge",
    format: "vendor-raw",
    kind: "route",
  });
  await workspace.save();
  assert.equal(saved.length, 0);
  assert.ok(get(workspace.state).error);
  workspace.destroy();
});
