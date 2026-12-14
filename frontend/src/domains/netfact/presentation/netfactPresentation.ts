import { tr } from "../../../lib/i18n.js";
import type { NetfactOverview } from "../model/overview.js";

export const healthLabels: Record<NetfactOverview["health"], string> = {
  loading: "netfactStatusLoading",
  unconfigured: "netfactStatusUnconfigured",
  attention: "netfactStatusAttention",
  registered: "netfactStatusRegistered",
  waiting: "netfactPendingSession",
};

export function formatNetfactBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const exponent = Math.min(3, Math.floor(Math.log(bytes) / Math.log(1024)));
  return `${(bytes / 1024 ** exponent).toFixed(exponent > 1 ? 1 : 0)} ${["B", "KiB", "MiB", "GiB"][exponent]}`;
}

export function formatNetfactTime(
  timestamp: number | null | undefined,
  language: string,
  timeOnly = false,
): string {
  if (
    timestamp === null ||
    timestamp === undefined ||
    !Number.isFinite(timestamp)
  )
    return "—";
  const date = new Date(timestamp);
  if (Number.isNaN(date.getTime())) return "—";
  return new Intl.DateTimeFormat(language === "en" ? "en-US" : "zh-CN", {
    ...(timeOnly ? {} : ({ month: "short", day: "numeric" } as const)),
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hour12: false,
  }).format(date);
}

export function netfactReasonText(reason: string): string {
  const key: Record<string, string> = {
    UNAVAILABLE: "netfactReasonUnavailable",
    UNAUTHENTICATED: "netfactReasonAuthentication",
    PERMISSION_DENIED: "netfactReasonPermission",
    NOT_FOUND: "netfactReasonNotFound",
    NEED_BASELINE: "netfactReasonBaseline",
    SESSION_CONFLICT: "netfactReasonSession",
    RESOURCE_EXHAUSTED: "netfactReasonCapacity",
  };
  return tr(key[reason] ?? "netfactReasonFallback");
}
