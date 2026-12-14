import { get, writable } from "svelte/store";
import { tr } from "../../../lib/i18n.js";
import { netfactApi } from "../infrastructure/netfactApi.js";
import { normalizerOptions } from "../model/normalizerOptions.js";
import {
  bindingDraft,
  bindingRequest,
  newBindingDraft,
} from "../model/bindings.js";
import type {
  NetfactApi,
  NetfactBinding,
  NetfactBindingDraft,
  NetfactBindingFilter,
  NetfactState,
  NetfactRule,
  NetfactRuleDraft,
} from "../model/types.js";
import {
  newRuleDraft,
  ruleDraft,
  ruleRequest,
  hasRuleSelector,
} from "../model/rules.js";

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export function createNetfactWorkspace(api: NetfactApi = netfactApi) {
  const state = writable<NetfactState>({
    normalizers: { normalizers: [], bindings: [] },
    timers: [],
    sinks: [],
    bindings: [],
    statuses: [],
    deliveries: [],
    connections: [],
    rules: [],
    selectorOptions: { groups: [], labels: [] },
    ruleDraft: newRuleDraft(),
    ruleEditorOpen: false,
    editingRule: false,
    rulePreview: null,
    previewing: false,
    previewError: "",
    draft: newBindingDraft(),
    editing: false,
    editorOpen: false,
    query: "",
    bindingFilter: "all",
    loaded: false,
    refreshedAt: null,
    loading: false,
    saving: false,
    error: "",
    messageKey: "",
  });
  let active = false;
  let lifecycle = 0;
  let loadVersion = 0;
  let previewVersion = 0;

  async function refresh(): Promise<void> {
    if (!active) return;
    const version = ++loadVersion;
    const context = lifecycle;
    state.update((value) => ({ ...value, loading: true, error: "" }));
    try {
      const sinksPromise = api.listSinks();
      const [
        sinks,
        bindings,
        statuses,
        deliveries,
        connections,
        rules,
        selectorOptions,
        normalizers,
        timers,
      ] = await Promise.all([
        sinksPromise,
        api.listBindings(),
        api.listStatus(),
        sinksPromise.then(([sink]) => {
          if (
            !sink ||
            !active ||
            context !== lifecycle ||
            version !== loadVersion
          )
            return [];
          return api.listDeliveries(sink.id);
        }),
        api.listConnections(),
        api.listRules(),
        api.listSelectorOptions(),
        api.listNormalizers(),
        api.listTimers(),
      ]);
      if (!active || context !== lifecycle || version !== loadVersion) return;
      state.update((value) => ({
        ...value,
        sinks,
        bindings,
        statuses,
        deliveries: deliveries.filter(
          (entry) =>
            entry.state === "blocked" && entry.sink_id === sinks[0]?.id,
        ),
        connections,
        rules,
        selectorOptions,
        normalizers,
        timers,
        loaded: true,
        refreshedAt: Date.now(),
      }));
    } catch (error) {
      if (active && context === lifecycle && version === loadVersion) {
        state.update((value) => ({ ...value, error: errorMessage(error) }));
      }
    } finally {
      if (active && context === lifecycle && version === loadVersion) {
        state.update((value) => ({ ...value, loading: false }));
      }
    }
  }

  function resetDraft(): void {
    if (get(state).saving) return;
    state.update((value) => ({
      ...value,
      draft: newBindingDraft(),
      editing: false,
      error: "",
      messageKey: "",
    }));
  }

  async function mutate(
    action: () => Promise<
      | NetfactBinding
      | NetfactRule
      | { ok: boolean }
      | import("../model/types.js").NetfactDelivery
      | import("../model/types.js").NetfactQueuedDelivery[]
    >,
    messageKey: string,
  ): Promise<void> {
    if (!active || get(state).saving || get(state).loading) return;
    const context = lifecycle;
    state.update((value) => ({
      ...value,
      saving: true,
      error: "",
      messageKey: "",
    }));
    try {
      await action();
      if (!active || context !== lifecycle) return;
      state.update((value) => ({
        ...value,
        draft: newBindingDraft(),
        editing: false,
        editorOpen: false,
        ruleEditorOpen: false,
        ruleDraft: newRuleDraft(),
        rulePreview: null,
        messageKey,
      }));
      await refresh();
    } catch (error) {
      if (active && context === lifecycle) {
        state.update((value) => ({ ...value, error: errorMessage(error) }));
      }
    } finally {
      if (active && context === lifecycle) {
        state.update((value) => ({ ...value, saving: false }));
      }
    }
  }

  function openCreate(): void {
    const value = get(state);
    if (value.saving || value.loading || !value.sinks.length) return;
    resetDraft();
    state.update((current) => ({ ...current, editorOpen: true }));
  }

  return {
    state,
    refresh,
    resetDraft,
    openCreate,
    openCreateRule() {
      const value = get(state);
      if (value.saving || value.loading || !value.sinks.length) return;
      previewVersion += 1;
      state.update((current) => ({
        ...current,
        ruleEditorOpen: true,
        editingRule: false,
        ruleDraft: newRuleDraft(),
        rulePreview: null,
        previewing: false,
        previewError: "",
        error: "",
        messageKey: "",
      }));
    },
    editRule(rule: NetfactRule) {
      const value = get(state);
      if (value.saving || value.loading || rule.sink_id !== value.sinks[0]?.id)
        return;
      previewVersion += 1;
      state.update((current) => ({
        ...current,
        ruleEditorOpen: true,
        editingRule: true,
        ruleDraft: ruleDraft(rule),
        rulePreview: null,
        previewing: false,
        previewError: "",
        error: "",
        messageKey: "",
      }));
    },
    setRuleEditorOpen(open: boolean) {
      if (get(state).saving || open) return;
      previewVersion += 1;
      state.update((value) => ({
        ...value,
        ruleEditorOpen: false,
        previewing: false,
      }));
    },
    updateRuleDraft(patch: Partial<NetfactRuleDraft>) {
      if (get(state).saving) return;
      previewVersion += 1;
      state.update((value) => ({
        ...value,
        ruleDraft: { ...value.ruleDraft, ...patch },
        rulePreview: null,
        previewError: "",
        previewing: false,
      }));
    },
    async previewRule() {
      const value = get(state);
      const sink = value.sinks[0];
      if (!active || !sink || value.saving || value.loading || value.previewing)
        return;
      const request = ruleRequest(sink.id, value.ruleDraft);
      if (!request.id || !request.format || !hasRuleSelector(request)) {
        state.update((current) => ({
          ...current,
          previewError: tr("netfactRuleRequired"),
        }));
        return;
      }
      if (
        !normalizerOptions(value.normalizers, null, "running").some(
          (option) => option.format === request.format,
        )
      ) {
        state.update((current) => ({
          ...current,
          previewError: tr("netfactNormalizerUnavailable"),
        }));
        return;
      }
      const version = ++previewVersion;
      const context = lifecycle;
      state.update((current) => ({
        ...current,
        previewing: true,
        previewError: "",
        rulePreview: null,
      }));
      try {
        const rulePreview = await api.previewRule(request);
        if (active && context === lifecycle && version === previewVersion)
          state.update((current) => ({ ...current, rulePreview }));
      } catch (error) {
        if (active && context === lifecycle && version === previewVersion)
          state.update((current) => ({
            ...current,
            previewError: errorMessage(error),
          }));
      } finally {
        if (active && context === lifecycle && version === previewVersion)
          state.update((current) => ({ ...current, previewing: false }));
      }
    },
    async saveRule() {
      const value = get(state);
      const sink = value.sinks[0];
      if (!sink) return;
      const request = ruleRequest(sink.id, value.ruleDraft);
      if (!request.id || !request.format || !hasRuleSelector(request)) {
        state.update((current) => ({
          ...current,
          error: tr("netfactRuleRequired"),
        }));
        return;
      }
      if (
        !normalizerOptions(value.normalizers, null, "running").some(
          (option) => option.format === request.format,
        )
      ) {
        state.update((current) => ({
          ...current,
          error: tr("netfactNormalizerUnavailable"),
        }));
        return;
      }
      previewVersion += 1;
      state.update((current) => ({ ...current, previewing: false }));
      await mutate(() => api.upsertRule(request), "netfactRuleSaved");
    },
    disableRule(rule: NetfactRule) {
      return mutate(
        () => api.disableRule({ sink_id: rule.sink_id, id: rule.id }),
        "netfactRuleDisabled",
      );
    },
    setEditorOpen(open: boolean) {
      if (get(state).saving) return;
      if (open) openCreate();
      else state.update((current) => ({ ...current, editorOpen: false }));
    },
    setQuery(query: string) {
      state.update((value) => ({ ...value, query }));
    },
    setBindingFilter(bindingFilter: NetfactBindingFilter) {
      state.update((value) => ({ ...value, bindingFilter }));
    },
    clearFilters() {
      state.update((value) => ({ ...value, query: "", bindingFilter: "all" }));
    },
    dismissMessage() {
      state.update((value) => ({ ...value, messageKey: "" }));
    },
    async setPageContext({
      active: nextActive,
    }: {
      active: boolean;
    }): Promise<void> {
      if (nextActive === active) return;
      active = nextActive;
      lifecycle += 1;
      loadVersion += 1;
      state.update((value) => ({
        ...value,
        loading: false,
        saving: false,
        editorOpen: nextActive && value.editorOpen,
        ruleEditorOpen: nextActive && value.ruleEditorOpen,
        previewing: false,
      }));
      if (active) await refresh();
    },
    destroy() {
      active = false;
      lifecycle += 1;
      loadVersion += 1;
      state.update((value) => ({
        ...value,
        loading: false,
        saving: false,
        editorOpen: false,
        ruleEditorOpen: false,
        previewing: false,
      }));
    },
    updateDraft(patch: Partial<NetfactBindingDraft>) {
      if (get(state).saving) return;
      state.update((value) => {
        const draft = { ...value.draft, ...patch };
        if (
          patch.connectionName !== undefined &&
          patch.connectionName !== value.draft.connectionName
        ) {
          const connection = value.connections.find(
            (entry) => entry.name === draft.connectionName,
          );
          if (
            !normalizerOptions(
              value.normalizers,
              connection?.profile,
              draft.kind,
            ).some((option) => option.format === draft.format)
          ) {
            draft.format = "";
          }
        }
        return { ...value, draft };
      });
    },
    edit(binding: NetfactBinding) {
      const value = get(state);
      if (
        value.saving ||
        value.loading ||
        binding.sink_id !== value.sinks[0]?.id
      )
        return;
      state.update((current) => ({
        ...current,
        draft: bindingDraft(binding),
        editing: true,
        editorOpen: true,
        error: "",
        messageKey: "",
      }));
    },
    async save(): Promise<void> {
      const value = get(state);
      const sink = value.sinks[0];
      if (!sink) return;
      const request = bindingRequest(sink.id, value.draft);
      if (!request.connection_name || !request.format) {
        state.update((current) => ({
          ...current,
          error: tr("netfactRequired"),
        }));
        return;
      }
      const connection = value.connections.find(
        (entry) => entry.name === request.connection_name,
      );
      if (
        !connection ||
        !normalizerOptions(
          value.normalizers,
          connection.profile,
          request.kind,
        ).some((option) => option.format === request.format)
      ) {
        state.update((current) => ({
          ...current,
          error: tr("netfactNormalizerUnavailable"),
        }));
        return;
      }
      await mutate(() => api.upsertBinding(request), "netfactSaved");
    },
    inherit(): Promise<void> {
      const value = get(state);
      const sink = value.sinks[0];
      if (!value.editing || !sink) return Promise.resolve();
      return mutate(
        () =>
          api.inheritBinding({
            sink_id: sink.id,
            connection_name: value.draft.connectionName,
            kind: value.draft.kind,
          }),
        "netfactInherited",
      );
    },
    collect(binding: NetfactBinding): Promise<void> {
      return mutate(
        () =>
          api.collect({
            sink_id: binding.sink_id,
            connection_name: binding.connection_name,
            kind: binding.kind,
          }),
        "netfactCollectionQueued",
      );
    },
    retryDelivery(id: number): Promise<void> {
      if (!get(state).deliveries.some((entry) => entry.id === id))
        return Promise.resolve();
      return mutate(() => api.retryDelivery(id), "netfactDeliveryRetried");
    },
    discardDelivery(id: number, reason: string): Promise<void> {
      if (
        !reason.trim() ||
        !get(state).deliveries.some((entry) => entry.id === id)
      )
        return Promise.resolve();
      return mutate(
        () => api.discardDelivery(id, reason.trim()),
        "netfactDeliveryDiscarded",
      );
    },
    disable(binding: NetfactBinding): Promise<void> {
      return mutate(
        () =>
          api.disableBinding({
            sink_id: binding.sink_id,
            connection_name: binding.connection_name,
            kind: binding.kind,
          }),
        "netfactDisabled",
      );
    },
  };
}
