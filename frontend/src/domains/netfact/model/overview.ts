import type {
  NetfactBinding,
  NetfactBindingFilter,
  NetfactState,
} from "./types.js";

export function filterBindings(
  bindings: NetfactBinding[],
  query: string,
  filter: NetfactBindingFilter,
): NetfactBinding[] {
  const search = query.trim().toLowerCase();
  return bindings.filter((binding) => {
    if (filter === "enabled" && !binding.enabled) return false;
    if (filter === "disabled" && binding.enabled) return false;
    return (
      !search ||
      [
        binding.connection_name,
        binding.device_id,
        binding.connection_id,
        binding.format,
        binding.kind,
        binding.dataset_id,
        binding.profile,
        binding.command,
        binding.mode,
        binding.sink_id,
      ].some((value) => value?.toLowerCase().includes(search))
    );
  });
}

export function queuePercentage(pending: number, capacity: number): number {
  if (capacity <= 0 || !Number.isFinite(pending) || !Number.isFinite(capacity))
    return 0;
  return Math.min(100, Math.max(0, (pending / capacity) * 100));
}

export function netfactOverview(state: NetfactState) {
  const sink = state.sinks[0] ?? null;
  const status =
    state.statuses.find((item) => item.sink_id === sink?.id) ?? null;
  const currentBindings = state.bindings.filter(
    (item) => item.sink_id === sink?.id,
  );
  const inherited = state.rules
    .filter((rule) => rule.sink_id === sink?.id && rule.enabled)
    .reduce((sum, rule) => sum + rule.effective_count, 0);
  const enabled =
    currentBindings.filter((item) => item.enabled).length + inherited;
  const health = !state.loaded
    ? "loading"
    : !sink
      ? "unconfigured"
      : status?.reason
        ? "attention"
        : status?.session_id
          ? "registered"
          : "waiting";
  return {
    sink,
    status,
    health,
    enabled,
    total: currentBindings.length + inherited,
    disabled: currentBindings.filter((item) => !item.enabled).length,
    filteredBindings: filterBindings(
      state.bindings,
      state.query,
      state.bindingFilter,
    ),
    enabledCount: state.bindings.filter((item) => item.enabled).length,
    disabledCount: state.bindings.filter((item) => !item.enabled).length,
    enabledConnections: state.connections.filter((item) => item.enabled),
    queueCountPercentage: queuePercentage(
      status?.pending_reports ?? 0,
      sink?.max_pending_reports ?? 0,
    ),
    queueBytesPercentage: queuePercentage(
      status?.pending_bytes ?? 0,
      sink?.max_pending_bytes ?? 0,
    ),
  };
}

export type NetfactOverview = ReturnType<typeof netfactOverview>;
