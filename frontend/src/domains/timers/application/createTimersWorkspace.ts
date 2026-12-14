import { get, writable } from "svelte/store";
import { timerApi } from "../infrastructure/timerApi.js";
import {
  newTimerDraft,
  type TimerApi,
  type TimerDefinition,
  type StoredTimer,
  type TimersState,
} from "../model/types.js";

export function createTimersWorkspace(api: TimerApi = timerApi) {
  const state = writable<TimersState>({
    timers: [],
    draft: newTimerDraft(),
    editingId: "",
    editorOpen: false,
    loading: false,
    saving: false,
    error: "",
    nextRuns: [],
  });
  let active = false;
  let lifecycle = 0;
  let loadVersion = 0;
  let previewVersion = 0;
  const message = (error: unknown) =>
    error instanceof Error ? error.message : String(error);
  async function refresh() {
    if (!active) return;
    const context = lifecycle,
      version = ++loadVersion;
    state.update((s) => ({ ...s, loading: true, error: "" }));
    try {
      const timers = await api.list();
      if (active && lifecycle === context && version === loadVersion)
        state.update((s) => ({ ...s, timers }));
    } catch (error) {
      if (active && lifecycle === context && version === loadVersion)
        state.update((s) => ({ ...s, error: message(error) }));
    } finally {
      if (active && lifecycle === context && version === loadVersion)
        state.update((s) => ({ ...s, loading: false }));
    }
  }
  async function mutate(action: () => Promise<unknown>, close = false) {
    if (!active || get(state).saving || get(state).loading) return;
    const context = lifecycle;
    state.update((s) => ({ ...s, saving: true, error: "" }));
    try {
      await action();
      if (!active || lifecycle !== context) return;
      if (close) {
        previewVersion++;
        state.update((s) => ({ ...s, editorOpen: false }));
      }
      await refresh();
    } catch (error) {
      if (active && lifecycle === context)
        state.update((s) => ({ ...s, error: message(error) }));
    } finally {
      if (active && lifecycle === context)
        state.update((s) => ({ ...s, saving: false }));
    }
  }
  async function preview() {
    const version = ++previewVersion,
      context = lifecycle;
    const { draft } = get(state);
    try {
      const result = await api.preview(draft);
      if (
        active &&
        lifecycle === context &&
        previewVersion === version &&
        get(state).editorOpen
      )
        state.update((s) => ({ ...s, nextRuns: result.next_runs, error: "" }));
    } catch (error) {
      if (
        active &&
        lifecycle === context &&
        previewVersion === version &&
        get(state).editorOpen
      )
        state.update((s) => ({ ...s, nextRuns: [], error: message(error) }));
    }
  }
  function close() {
    if (get(state).saving) return;
    previewVersion++;
    state.update((s) => ({ ...s, editorOpen: false, nextRuns: [] }));
  }
  return {
    state,
    refresh,
    preview,
    close,
    async setPageContext({ active: next }: { active: boolean }) {
      if (next === active) return;
      active = next;
      lifecycle++;
      loadVersion++;
      previewVersion++;
      state.update((s) => ({
        ...s,
        loading: false,
        saving: false,
        editorOpen: false,
      }));
      if (active) await refresh();
    },
    destroy() {
      active = false;
      lifecycle++;
      loadVersion++;
      previewVersion++;
    },
    edit(timer?: StoredTimer) {
      if (get(state).saving || get(state).loading) return;
      previewVersion++;
      const draft = timer
        ? {
            name: timer.name,
            cron_expression: timer.cron_expression,
            timezone: timer.timezone,
            enabled: timer.enabled,
          }
        : newTimerDraft();
      state.update((s) => ({
        ...s,
        draft,
        editingId: timer?.id ?? "",
        editorOpen: true,
        nextRuns: [],
        error: "",
      }));
    },
    patch(patch: Partial<TimerDefinition>) {
      if (get(state).saving) return;
      previewVersion++;
      state.update((s) => ({
        ...s,
        draft: { ...s.draft, ...patch },
        nextRuns: [],
      }));
    },
    save() {
      const { draft, editingId } = get(state);
      return mutate(
        () => (editingId ? api.update(editingId, draft) : api.create(draft)),
        true,
      );
    },
    toggle(timer: StoredTimer) {
      return mutate(() => api.setEnabled(timer.id, !timer.enabled));
    },
    remove(timer: StoredTimer) {
      return mutate(() => api.remove(timer.id));
    },
  };
}
