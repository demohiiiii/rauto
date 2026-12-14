import assert from "node:assert/strict";
import test from "node:test";
import { get } from "svelte/store";
import { createNormalizersWorkspace } from "../src/domains/netfact/application/createNormalizersWorkspace.js";
import {
  newNormalizerDraft,
  normalizerDraft,
  normalizerDefinition,
  normalizerKey,
  normalizerIssue,
  parseNormalizerPackage,
  filterNormalizers,
  type NetfactNormalizer,
  type NetfactNormalizerApi,
  type NetfactNormalizerCatalog,
} from "../src/domains/netfact/model/normalizers.js";
import {
  listNetfactNormalizers,
  registerNetfactNormalizer,
  bindNetfactNormalizer,
} from "../src/api/client.js";

const builtin: NetfactNormalizer = {
  id: "builtin.huawei-vrp",
  version: "1",
  textfsm: "Value LINE (.*\\S.*)\n\nStart\n  ^${LINE}$$ -> Record\n",
  script: "fn normalize(input) { #{data: input.rows} }",
  complete: true,
};
const custom: NetfactNormalizer = {
  ...builtin,
  id: "vendor.example",
  version: "2",
  textfsm: null,
  complete: false,
};
const initial: NetfactNormalizerCatalog = {
  normalizers: [builtin],
  bindings: [
    {
      profile: "huawei",
      format: "huawei-vrp-running-config",
      normalizer_id: builtin.id,
      version: "1",
    },
  ],
};

function fixture(overrides: Partial<NetfactNormalizerApi> = {}) {
  let catalog = structuredClone(initial);
  const registered: NetfactNormalizer[] = [];
  const api: NetfactNormalizerApi = {
    async list() {
      return structuredClone(catalog);
    },
    async register(definition) {
      registered.push(definition);
      catalog.normalizers.push(definition);
      return definition;
    },
    async bind(binding) {
      catalog.bindings = [binding];
      return binding;
    },
    ...overrides,
  };
  return { workspace: createNormalizersWorkspace(api), registered };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<T>((yes, no) => {
    resolve = yes;
    reject = no;
  });
  return { promise, resolve, reject };
}

test("normalizers load without a sink, expose complete source and filter by effective bindings", async () => {
  let calls = 0;
  const { workspace } = fixture({
    async list() {
      calls++;
      return initial;
    },
  });
  await workspace.refresh();
  assert.equal(calls, 0);
  await workspace.setPageContext({ active: true });
  const state = get(workspace.state);
  assert.equal(state.selectedKey, normalizerKey(builtin));
  assert.equal(state.catalog.normalizers[0].textfsm, builtin.textfsm);
  assert.deepEqual(
    filterNormalizers(state.catalog, " HUAWEI-VRP-RUNNING-CONFIG "),
    [builtin],
  );
  assert.deepEqual(filterNormalizers(state.catalog, "missing"), []);
  workspace.destroy();
});

test("custom versions retain source exactly, remain unbound until selected and replace only a matching binding", async () => {
  const { workspace, registered } = fixture();
  await workspace.setPageContext({ active: true });
  workspace.openCreate(builtin);
  assert.equal(get(workspace.state).draft.id, "custom.huawei-vrp");
  assert.equal(get(workspace.state).draft.textfsm, builtin.textfsm);
  workspace.updateDraft({
    id: " vendor.example ",
    version: " 2 ",
    script: "\nfn normalize(input) { #{data: input.rows} }\n",
    useTextfsm: false,
    complete: false,
  });
  await workspace.register();
  assert.equal(registered[0].id, "vendor.example");
  assert.equal(registered[0].version, "2");
  assert.equal(registered[0].textfsm, null);
  assert.equal(registered[0].script.startsWith("\n"), true);
  assert.equal(get(workspace.state).editorOpen, false);
  assert.equal(
    get(workspace.state).catalog.bindings[0].normalizer_id,
    builtin.id,
  );
  workspace.setBinding({
    profile: "huawei",
    format: "huawei-vrp-running-config",
  });
  await workspace.bind();
  assert.equal(get(workspace.state).catalog.bindings.length, 1);
  assert.equal(
    get(workspace.state).catalog.bindings[0].normalizer_id,
    "vendor.example",
  );
  workspace.openCreate(registered[0]);
  assert.equal(get(workspace.state).draft.id, "vendor.example");
  assert.equal(get(workspace.state).draft.version, "");
  workspace.destroy();
});

test("registration rejects reserved IDs and retains draft after compile or immutable-version errors", async () => {
  let calls = 0;
  const { workspace } = fixture({
    async register() {
      calls++;
      throw new Error("version is immutable");
    },
  });
  await workspace.setPageContext({ active: true });
  workspace.openCreate();
  workspace.updateDraft({ id: "builtin.custom" });
  await workspace.register();
  assert.equal(calls, 0);
  workspace.updateDraft({ id: "vendor.example" });
  const draft = get(workspace.state).draft;
  await workspace.register();
  assert.equal(get(workspace.state).editorOpen, true);
  assert.equal(get(workspace.state).editorError, "version is immutable");
  assert.deepEqual(get(workspace.state).draft, draft);
  assert.equal(get(workspace.state).saving, null);
  workspace.destroy();
});

test("registration locks the draft, prevents duplicate submissions and preserves success after refresh failure", async () => {
  const pending = deferred<NetfactNormalizer>();
  let calls = 0;
  let loads = 0;
  const { workspace } = fixture({
    async list() {
      if (++loads > 1) throw new Error("refresh failed");
      return initial;
    },
    register() {
      calls++;
      return pending.promise;
    },
  });
  await workspace.setPageContext({ active: true });
  workspace.openCreate();
  workspace.updateDraft({ id: custom.id });
  const saving = workspace.register();
  workspace.updateDraft({ id: "changed" });
  workspace.close();
  await workspace.register();
  assert.equal(calls, 1);
  assert.equal(get(workspace.state).draft.id, custom.id);
  assert.equal(get(workspace.state).editorOpen, true);
  pending.resolve(custom);
  await saving;
  assert.equal(get(workspace.state).selectedKey, normalizerKey(custom));
  assert.equal(get(workspace.state).messageKey, "normalizerRegistered");
  assert.equal(get(workspace.state).error, "refresh failed");
  assert.equal(get(workspace.state).editorOpen, false);
  workspace.destroy();
});

test("JSON imports validate contracts and late file reads cannot overwrite an edited or reopened draft", async () => {
  const { workspace } = fixture();
  await workspace.setPageContext({ active: true });
  workspace.openCreate();
  await workspace.importPackage({
    size: 12,
    async text() {
      return "{invalid";
    },
  });
  assert.notEqual(get(workspace.state).editorError, "");
  await workspace.importPackage({
    size: 200,
    async text() {
      return JSON.stringify(custom);
    },
  });
  assert.equal(get(workspace.state).draft.id, custom.id);
  const pending = deferred<string>();
  const reading = workspace.importPackage({
    size: 200,
    text: () => pending.promise,
  });
  workspace.updateDraft({ id: "vendor.edited" });
  pending.resolve(JSON.stringify(builtin));
  await reading;
  assert.equal(get(workspace.state).draft.id, "vendor.edited");
  assert.equal(get(workspace.state).importing, false);
  const next = deferred<string>();
  const closing = workspace.importPackage({
    size: 200,
    text: () => next.promise,
  });
  workspace.close();
  workspace.openCreate();
  next.resolve(JSON.stringify(custom));
  await closing;
  assert.equal(get(workspace.state).draft.id, "");
  let read = false;
  await workspace.importPackage({
    size: 1024 * 1024 + 1,
    async text() {
      read = true;
      return "{}";
    },
  });
  assert.equal(read, false);
  workspace.destroy();
});

test("inactive pages discard stale catalog, binding and registration responses", async () => {
  const old = deferred<NetfactNormalizerCatalog>();
  let calls = 0;
  const { workspace } = fixture({
    list() {
      return ++calls === 1
        ? old.promise
        : Promise.resolve({ normalizers: [custom], bindings: [] });
    },
  });
  const loading = workspace.setPageContext({ active: true });
  await workspace.refresh();
  old.resolve(initial);
  await loading;
  assert.equal(get(workspace.state).catalog.normalizers[0].id, custom.id);
  const binding = deferred<(typeof initial.bindings)[0]>();
  const savingDefinition = deferred<NetfactNormalizer>();
  const second = fixture({
    bind: () => binding.promise,
    register: () => savingDefinition.promise,
  }).workspace;
  await second.setPageContext({ active: true });
  second.setBinding({ profile: "huawei", format: "new-format" });
  const request = second.bind();
  await second.setPageContext({ active: false });
  binding.resolve({ ...initial.bindings[0], format: "new-format" });
  await request;
  assert.equal(
    get(second.state).catalog.bindings[0].format,
    initial.bindings[0].format,
  );
  await second.setPageContext({ active: true });
  second.openCreate();
  second.updateDraft({ id: custom.id });
  const registration = second.register();
  second.destroy();
  savingDefinition.resolve(custom);
  await registration;
  assert.equal(get(second.state).catalog.normalizers.length, 1);
  assert.equal(get(second.state).saving, null);
  workspace.destroy();
});

test("package parsing preserves optional defaults, rejects extra authority fields and enforces UTF-8 budgets", () => {
  const minimal = parseNormalizerPackage(
    JSON.stringify({ id: "vendor.test", version: "1", script: custom.script }),
  );
  assert.equal(minimal.definition?.complete, false);
  assert.equal(minimal.definition?.textfsm, null);
  for (const extra of [
    { complete: "true" },
    { textfsm: 1 },
    { space_id: "east" },
    { id: 4 },
  ]) {
    assert.ok(
      parseNormalizerPackage(JSON.stringify({ ...custom, ...extra })).errorKey,
    );
  }
  assert.ok(normalizerIssue({ ...custom, id: "中".repeat(86) }));
  assert.ok(normalizerIssue({ ...custom, version: "bad\nversion" }));
  assert.ok(normalizerIssue({ ...custom, script: "x".repeat(256 * 1024 + 1) }));
  assert.ok(normalizerIssue({ ...custom, textfsm: "" }));
  assert.equal(normalizerDefinition(newNormalizerDraft()).complete, false);
});

test("normalizer API adapters preserve source and explicit binding contracts", async (t) => {
  const calls: { path: string; method: string; body: object | null }[] = [];
  t.mock.method(
    globalThis,
    "fetch",
    async (path: string, init: RequestInit) => {
      calls.push({
        path,
        method: init.method ?? "GET",
        body: init.body ? JSON.parse(String(init.body)) : null,
      });
      return Response.json({});
    },
  );
  await listNetfactNormalizers();
  await registerNetfactNormalizer(custom);
  await bindNetfactNormalizer(initial.bindings[0]);
  assert.deepEqual(calls, [
    { path: "/api/netfact/normalizers", method: "GET", body: null },
    { path: "/api/netfact/normalizers", method: "POST", body: custom },
    {
      path: "/api/netfact/normalizers/bindings",
      method: "PUT",
      body: initial.bindings[0],
    },
  ]);
});

test("dataset declarations round trip through editing and JSON packages", () => {
  const dataset = { ...custom, dataset_id: "routing.ipv4" };
  assert.deepEqual(normalizerDefinition(normalizerDraft(dataset)), dataset);
  assert.deepEqual(parseNormalizerPackage(JSON.stringify(dataset)), {
    definition: dataset,
  });
  assert.equal(
    normalizerDefinition(newNormalizerDraft()).dataset_id,
    undefined,
  );
  assert.equal(
    normalizerIssue({ ...dataset, dataset_id: "路".repeat(22) }),
    "normalizerDatasetInvalid",
  );
  assert.equal(
    parseNormalizerPackage(JSON.stringify({ ...dataset, dataset_id: 1 }))
      .errorKey,
    "normalizerPackageInvalid",
  );
});
