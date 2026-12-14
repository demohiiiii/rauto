import { get, writable } from "svelte/store";
import { tr } from "$lib/i18n.js";
import { normalizersApi } from "../infrastructure/normalizersApi.js";
import {
  MAX_NORMALIZER_PACKAGE_BYTES,
  newNormalizerDraft,
  normalizerDefinition,
  normalizerDraft,
  normalizerIssue,
  normalizerKey,
  parseNormalizerPackage,
  selectedNormalizer,
  normalizerBindings,
  type NetfactNormalizer,
  type NetfactNormalizerApi,
  type NormalizerDraft,
  type NormalizersState,
} from "../model/normalizers.js";

const message = (error: unknown) =>
  error instanceof Error ? error.message : String(error);

export function createNormalizersWorkspace(
  api: NetfactNormalizerApi = normalizersApi,
) {
  const state = writable<NormalizersState>({
    catalog: { normalizers: [], bindings: [] },
    selectedKey: "",
    query: "",
    loading: false,
    loaded: false,
    saving: null,
    importing: false,
    editorOpen: false,
    draft: newNormalizerDraft(),
    profile: "",
    format: "",
    error: "",
    editorError: "",
    messageKey: "",
  });
  let active = false;
  let lifecycle = 0;
  let loadVersion = 0;
  let importVersion = 0;
  const current = (context: number) => active && context === lifecycle;
  const busy = () => !!get(state).saving;

  async function refresh() {
    if (!active) return;
    const context = lifecycle;
    const version = ++loadVersion;
    state.update((s) => ({ ...s, loading: true, error: "" }));
    try {
      const catalog = await api.list();
      if (!current(context) || version !== loadVersion) return;
      state.update((s) => ({
        ...s,
        catalog,
        loaded: true,
        selectedKey: catalog.normalizers.some(
          (n) => normalizerKey(n) === s.selectedKey,
        )
          ? s.selectedKey
          : catalog.normalizers[0]
            ? normalizerKey(catalog.normalizers[0])
            : "",
      }));
    } catch (error) {
      if (current(context) && version === loadVersion)
        state.update((s) => ({ ...s, error: message(error) }));
    } finally {
      if (current(context) && version === loadVersion)
        state.update((s) => ({ ...s, loading: false }));
    }
  }

  function select(value: NetfactNormalizer) {
    if (busy()) return;
    const bindings = normalizerBindings(get(state).catalog, value);
    state.update((s) => ({
      ...s,
      selectedKey: normalizerKey(value),
      error: "",
      messageKey: "",
      profile: bindings[0]?.profile ?? "",
      format: bindings[0]?.format ?? "",
    }));
  }

  function close() {
    if (busy()) return;
    importVersion++;
    state.update((s) => ({ ...s, editorOpen: false, importing: false }));
  }

  return {
    state,
    refresh,
    select,
    close,
    setQuery(query: string) {
      state.update((s) => ({ ...s, query }));
    },
    setBinding(patch: Partial<Pick<NormalizersState, "profile" | "format">>) {
      if (!busy()) state.update((s) => ({ ...s, ...patch }));
    },
    openCreate(value?: NetfactNormalizer) {
      if (!active || busy()) return;
      importVersion++;
      const draft = value ? normalizerDraft(value) : newNormalizerDraft();
      if (value) {
        draft.id = value.id.startsWith("builtin.")
          ? value.id.replace(/^builtin\./, "custom.")
          : value.id;
        draft.version = value.id.startsWith("builtin.") ? "1" : "";
      }
      state.update((s) => ({
        ...s,
        draft,
        editorOpen: true,
        importing: false,
        editorError: "",
        messageKey: "",
      }));
    },
    updateDraft(patch: Partial<NormalizerDraft>) {
      if (busy()) return;
      importVersion++;
      state.update((s) => ({
        ...s,
        draft: { ...s.draft, ...patch },
        importing: false,
        editorError: "",
      }));
    },
    async importPackage(file: { size: number; text(): Promise<string> }) {
      if (!active || busy() || !get(state).editorOpen) return;
      const context = lifecycle;
      const version = ++importVersion;
      state.update((s) => ({ ...s, importing: true, editorError: "" }));
      try {
        if (file.size > MAX_NORMALIZER_PACKAGE_BYTES) {
          state.update((s) => ({
            ...s,
            editorError: tr("normalizerPackageTooLarge"),
          }));
          return;
        }
        const result = parseNormalizerPackage(await file.text());
        if (!current(context) || version !== importVersion) return;
        state.update((s) =>
          result.definition
            ? { ...s, draft: normalizerDraft(result.definition) }
            : { ...s, editorError: tr(result.errorKey) },
        );
      } catch (error) {
        if (current(context) && version === importVersion)
          state.update((s) => ({ ...s, editorError: message(error) }));
      } finally {
        if (current(context) && version === importVersion)
          state.update((s) => ({ ...s, importing: false }));
      }
    },
    async register() {
      const snapshot = get(state);
      if (
        !active ||
        busy() ||
        snapshot.loading ||
        snapshot.importing ||
        !snapshot.editorOpen
      )
        return;
      const definition = normalizerDefinition(snapshot.draft);
      const issue = normalizerIssue(definition);
      if (issue) {
        state.update((s) => ({ ...s, editorError: tr(issue) }));
        return;
      }
      const context = lifecycle;
      importVersion++;
      state.update((s) => ({
        ...s,
        saving: "register",
        editorError: "",
        messageKey: "",
      }));
      try {
        const saved = await api.register(definition);
        if (!current(context)) return;
        state.update((s) => ({
          ...s,
          editorOpen: false,
          selectedKey: normalizerKey(saved),
          profile: "",
          format: "",
          catalog: {
            ...s.catalog,
            normalizers: [
              ...s.catalog.normalizers.filter(
                (n) => normalizerKey(n) !== normalizerKey(saved),
              ),
              saved,
            ],
          },
          messageKey: "normalizerRegistered",
        }));
        await refresh();
      } catch (error) {
        if (current(context))
          state.update((s) => ({ ...s, editorError: message(error) }));
      } finally {
        if (current(context)) state.update((s) => ({ ...s, saving: null }));
      }
    },
    async bind() {
      const snapshot = get(state);
      const definition = selectedNormalizer(snapshot);
      if (!active || busy() || snapshot.loading || !definition) return;
      const binding = {
        profile: snapshot.profile.trim(),
        format: snapshot.format.trim(),
        normalizer_id: definition.id,
        version: definition.version,
      };
      if (
        !binding.profile ||
        !binding.format ||
        binding.profile === "autodetect"
      ) {
        state.update((s) => ({ ...s, error: tr("normalizerBindingRequired") }));
        return;
      }
      const context = lifecycle;
      state.update((s) => ({
        ...s,
        saving: "bind",
        error: "",
        messageKey: "",
      }));
      try {
        const saved = await api.bind(binding);
        if (!current(context)) return;
        state.update((s) => ({
          ...s,
          catalog: {
            ...s.catalog,
            bindings: [
              ...s.catalog.bindings.filter(
                (b) => b.profile !== saved.profile || b.format !== saved.format,
              ),
              saved,
            ],
          },
          messageKey: "normalizerBindingSaved",
        }));
      } catch (error) {
        if (current(context))
          state.update((s) => ({ ...s, error: message(error) }));
      } finally {
        if (current(context)) state.update((s) => ({ ...s, saving: null }));
      }
    },
    async setPageContext(next: { active: boolean }) {
      if (active === next.active) return;
      active = next.active;
      lifecycle++;
      loadVersion++;
      importVersion++;
      state.update((s) => ({
        ...s,
        loading: false,
        saving: null,
        importing: false,
        editorOpen: active && s.editorOpen,
      }));
      if (active) await refresh();
    },
    destroy() {
      active = false;
      lifecycle++;
      loadVersion++;
      importVersion++;
      state.update((s) => ({
        ...s,
        loading: false,
        saving: null,
        importing: false,
        editorOpen: false,
      }));
    },
  };
}
