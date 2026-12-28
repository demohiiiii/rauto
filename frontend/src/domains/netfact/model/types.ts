import type { StoredTimer } from "$domains/timers/index.js";
import type { NetfactNormalizerCatalog } from "./normalizers.js";

export interface NetfactSink {
  id: string;
  endpoint: string;
  space_id: string;
  auth?:
    | { mode: "none"; agent_id: string }
    | { mode: "password"; username: string; password_env: string };
  ca_file: string | null;
  server_name: string | null;
  allow_insecure: boolean;
  create_space: boolean;
  enabled: boolean;
  max_pending_reports: number;
  max_pending_bytes: number;
}

export interface NetfactQueuedDelivery {
  id: number;
  sink_id: string;
}

export type NetfactDeliveryState =
  | "captured"
  | "ready"
  | "accepted"
  | "published"
  | "quarantined"
  | "failed"
  | "rejected"
  | "blocked";

export interface NetfactDelivery {
  id: number;
  sink_id: string;
  device_id: string;
  snapshot_id: string;
  report_id: string | null;
  sequence: number | null;
  receipt_id: string | null;
  state: NetfactDeliveryState;
  attempts: number;
  reason: string | null;
  state_seq: number | null;
  disposition: string | null;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface NetfactBinding {
  timer_id?: string | null;
  sink_id: string;
  connection_name: string;
  device_id: string;
  connection_id: string;
  format: string;
  kind: string;
  dataset_id?: string | null;
  enabled: boolean;
  profile: string | null;
  command: string | null;
  mode: string | null;
}

export interface NetfactBindingRequest {
  timer_id?: string | null;
  sink_id: string;
  connection_name: string;
  device_id?: string | null;
  connection_id?: string | null;
  format: string;
  kind: string;
  enabled: boolean;
}

export interface NetfactBindingKey {
  sink_id: string;
  connection_name: string;
  kind: string;
}

export interface NetfactSinkStatus {
  sink_id: string;
  session_id: string | null;
  agent_id: string | null;
  pending_reports: number;
  pending_bytes: number;
  oldest_pending_at_ms: number | null;
  last_ack_at_ms: number | null;
  last_published_at_ms: number | null;
  reason: string | null;
}

export interface NetfactConnectionOption {
  name: string;
  enabled: boolean;
  profile: string | null;
  collectionKinds?: string[];
  groups?: string[];
  labels?: string[];
}

export interface NetfactBindingSelector {
  groups: string[];
  labels: string[];
  vendor_regex: string | null;
  model_regex: string | null;
  version_regex: string | null;
}

export interface NetfactRuleRequest {
  timer_id?: string | null;
  id: string;
  sink_id: string;
  selector: NetfactBindingSelector;
  format: string;
  kind: string;
  enabled: boolean;
}

export interface NetfactRule extends NetfactRuleRequest {
  matched_count: number;
  effective_count: number;
  conflict_count: number;
}

export interface NetfactRuleMatch {
  connection_name: string;
  profile: string | null;
  vendor: string | null;
  device_model: string | null;
  serial_number: string | null;
  software_version: string | null;
  groups: string[];
  labels: string[];
  enabled: boolean;
  host: string | null;
  overridden: boolean;
  conflicts: string[];
}

export interface NetfactRulePreview {
  matched_count: number;
  effective_count: number;
  conflict_count: number;
  devices: NetfactRuleMatch[];
}

export interface NetfactRuleDraft {
  timerId: string;
  id: string;
  groups: string[];
  labels: string[];
  vendorRegex: string;
  modelRegex: string;
  versionRegex: string;
  format: string;
}

export interface NetfactApi {
  listTimers(): Promise<StoredTimer[]>;
  collect(request: NetfactBindingKey): Promise<NetfactQueuedDelivery[]>;
  listNormalizers(): Promise<NetfactNormalizerCatalog>;
  listSinks(): Promise<NetfactSink[]>;
  listBindings(): Promise<NetfactBinding[]>;
  listStatus(): Promise<NetfactSinkStatus[]>;
  listDeliveries(sinkId: string | null): Promise<NetfactDelivery[]>;
  retryDelivery(id: number): Promise<NetfactDelivery>;
  discardDelivery(id: number, reason: string): Promise<NetfactDelivery>;
  listConnections(): Promise<NetfactConnectionOption[]>;
  upsertBinding(request: NetfactBindingRequest): Promise<NetfactBinding>;
  disableBinding(request: NetfactBindingKey): Promise<{ ok: boolean }>;
  listRules(): Promise<NetfactRule[]>;
  inheritBinding(request: NetfactBindingKey): Promise<{ ok: boolean }>;
  listSelectorOptions(): Promise<{ groups: string[]; labels: string[] }>;
  upsertRule(request: NetfactRuleRequest): Promise<NetfactRule>;
  disableRule(request: {
    sink_id: string;
    id: string;
  }): Promise<{ ok: boolean }>;
  previewRule(request: NetfactRuleRequest): Promise<NetfactRulePreview>;
}

export interface NetfactBindingDraft {
  timerId: string;
  kind: string;
  connectionName: string;
  deviceId: string;
  connectionId: string;
  format: string;
}

export interface NetfactState {
  timers: StoredTimer[];
  normalizers: NetfactNormalizerCatalog;
  sinks: NetfactSink[];
  bindings: NetfactBinding[];
  statuses: NetfactSinkStatus[];
  deliveries: NetfactDelivery[];
  connections: NetfactConnectionOption[];
  rules: NetfactRule[];
  selectorOptions: { groups: string[]; labels: string[] };
  ruleDraft: NetfactRuleDraft;
  ruleEditorOpen: boolean;
  editingRule: boolean;
  rulePreview: NetfactRulePreview | null;
  previewing: boolean;
  previewError: string;
  draft: NetfactBindingDraft;
  editing: boolean;
  editorOpen: boolean;
  query: string;
  bindingFilter: NetfactBindingFilter;
  loaded: boolean;
  refreshedAt: number | null;
  loading: boolean;
  saving: boolean;
  error: string;
  messageKey: string;
}

export type NetfactBindingFilter = "all" | "enabled" | "disabled";
