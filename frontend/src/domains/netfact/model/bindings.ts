import type {
  NetfactBinding,
  NetfactBindingDraft,
  NetfactBindingRequest,
} from "./types.js";

export function newBindingDraft(): NetfactBindingDraft {
  return {
    timerId: "",
    kind: "running",
    connectionName: "",
    deviceId: "",
    connectionId: "",
    format: "",
  };
}

export function bindingDraft(binding: NetfactBinding): NetfactBindingDraft {
  return {
    timerId: binding.timer_id ?? "",
    kind: binding.kind,
    connectionName: binding.connection_name,
    deviceId: binding.device_id,
    connectionId: binding.connection_id,
    format: binding.format,
  };
}

export function bindingRequest(
  sinkId: string,
  draft: NetfactBindingDraft,
): NetfactBindingRequest {
  return {
    ...(draft.timerId ? { timer_id: draft.timerId } : {}),
    sink_id: sinkId,
    connection_name: draft.connectionName,
    device_id: draft.deviceId.trim() || null,
    connection_id: draft.connectionId.trim() || null,
    format: draft.format.trim(),
    kind: draft.kind,
    enabled: true,
  };
}
