import type {
  NetfactRule,
  NetfactRuleDraft,
  NetfactRuleRequest,
} from "./types.js";

export function newRuleDraft(): NetfactRuleDraft {
  return {
    timerId: "",
    id: "",
    groups: [],
    labels: [],
    vendorRegex: "",
    modelRegex: "",
    versionRegex: "",
    format: "",
  };
}

export function ruleDraft(rule: NetfactRule): NetfactRuleDraft {
  return {
    timerId: rule.timer_id ?? "",
    id: rule.id,
    groups: [...rule.selector.groups],
    labels: [...rule.selector.labels],
    vendorRegex: rule.selector.vendor_regex ?? "",
    modelRegex: rule.selector.model_regex ?? "",
    versionRegex: rule.selector.version_regex ?? "",
    format: rule.format,
  };
}

export function ruleRequest(
  sinkId: string,
  draft: NetfactRuleDraft,
): NetfactRuleRequest {
  return {
    ...(draft.timerId ? { timer_id: draft.timerId } : {}),
    sink_id: sinkId,
    id: draft.id.trim(),
    selector: {
      groups: [
        ...new Set(draft.groups.map((value) => value.trim()).filter(Boolean)),
      ],
      labels: [
        ...new Set(draft.labels.map((value) => value.trim()).filter(Boolean)),
      ],
      vendor_regex: draft.vendorRegex.trim() || null,
      model_regex: draft.modelRegex.trim() || null,
      version_regex: draft.versionRegex.trim() || null,
    },
    format: draft.format.trim(),
    kind: "running",
    enabled: true,
  };
}

export function hasRuleSelector(request: NetfactRuleRequest): boolean {
  const value = request.selector;
  return !!(
    value.groups.length ||
    value.labels.length ||
    value.vendor_regex ||
    value.model_regex ||
    value.version_regex
  );
}
