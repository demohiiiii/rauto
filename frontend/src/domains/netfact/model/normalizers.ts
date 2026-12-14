export interface NetfactNormalizer {
  dataset_id?: string | null;
  id: string;
  version: string;
  textfsm: string | null;
  script: string;
  complete: boolean;
}

export interface NetfactNormalizerBinding {
  profile: string;
  format: string;
  normalizer_id: string;
  version: string;
}

export interface NetfactNormalizerCatalog {
  normalizers: NetfactNormalizer[];
  bindings: NetfactNormalizerBinding[];
}

export interface NetfactNormalizerApi {
  list(): Promise<NetfactNormalizerCatalog>;
  register(definition: NetfactNormalizer): Promise<NetfactNormalizer>;
  bind(binding: NetfactNormalizerBinding): Promise<NetfactNormalizerBinding>;
}

export interface NormalizerDraft {
  datasetId: string;
  id: string;
  version: string;
  script: string;
  textfsm: string;
  useTextfsm: boolean;
  complete: boolean;
}

export interface NormalizersState {
  catalog: NetfactNormalizerCatalog;
  selectedKey: string;
  query: string;
  loading: boolean;
  loaded: boolean;
  saving: "register" | "bind" | null;
  importing: boolean;
  editorOpen: boolean;
  draft: NormalizerDraft;
  profile: string;
  format: string;
  error: string;
  editorError: string;
  messageKey: string;
}

export const MAX_NORMALIZER_PACKAGE_BYTES = 1024 * 1024;
const MAX_SOURCE_BYTES = 256 * 1024;
const bytes = (value: string) => new TextEncoder().encode(value).length;

export function normalizerKey(
  value: Pick<NetfactNormalizer, "id" | "version">,
): string {
  return JSON.stringify([value.id, value.version]);
}

export function newNormalizerDraft(): NormalizerDraft {
  return {
    datasetId: "",
    id: "",
    version: "1",
    script:
      "// input.rows must follow the loaded IETF models.\nfn normalize(input) {\n    #{data: input.rows}\n}\n",
    textfsm: "",
    useTextfsm: false,
    complete: false,
  };
}

export function normalizerDraft(value: NetfactNormalizer): NormalizerDraft {
  return {
    ...value,
    datasetId: value.dataset_id ?? "",
    textfsm: value.textfsm ?? "",
    useTextfsm: value.textfsm !== null,
  };
}

export function normalizerDefinition(
  draft: NormalizerDraft,
): NetfactNormalizer {
  return {
    ...(draft.datasetId.trim() ? { dataset_id: draft.datasetId.trim() } : {}),
    id: draft.id.trim(),
    version: draft.version.trim(),
    script: draft.script,
    textfsm: draft.useTextfsm ? draft.textfsm : null,
    complete: draft.complete,
  };
}

export function normalizerIssue(
  value: NetfactNormalizer,
  allowBuiltin = false,
): string {
  if (
    [value.id, value.version].some(
      (field) => !field || bytes(field) > 256 || /[\p{Cc}]/u.test(field),
    )
  )
    return "normalizerIdentityInvalid";
  if (
    value.dataset_id != null &&
    (!value.dataset_id ||
      bytes(value.dataset_id) > 64 ||
      /[\p{Cc}]/u.test(value.dataset_id))
  )
    return "normalizerDatasetInvalid";
  if (!allowBuiltin && value.id.startsWith("builtin."))
    return "normalizerBuiltinReserved";
  if (
    !value.script.trim() ||
    bytes(value.script) > MAX_SOURCE_BYTES ||
    (value.textfsm !== null &&
      (!value.textfsm.trim() || bytes(value.textfsm) > MAX_SOURCE_BYTES))
  )
    return "normalizerSourceInvalid";
  return "";
}

export function parseNormalizerPackage(
  source: string,
):
  | { definition: NetfactNormalizer; errorKey?: never }
  | { definition?: never; errorKey: string } {
  if (bytes(source) > MAX_NORMALIZER_PACKAGE_BYTES)
    return { errorKey: "normalizerPackageTooLarge" };
  let value: unknown;
  try {
    value = JSON.parse(source);
  } catch {
    return { errorKey: "normalizerPackageInvalid" };
  }
  if (value === null || typeof value !== "object" || Array.isArray(value))
    return { errorKey: "normalizerPackageInvalid" };
  const fields = Object.keys(value);
  if (
    fields.some(
      (key) =>
        ![
          "id",
          "version",
          "script",
          "textfsm",
          "complete",
          "dataset_id",
        ].includes(key),
    ) ||
    ("dataset_id" in value &&
      value.dataset_id !== null &&
      typeof value.dataset_id !== "string") ||
    !("id" in value) ||
    typeof value.id !== "string" ||
    !("version" in value) ||
    typeof value.version !== "string" ||
    !("script" in value) ||
    typeof value.script !== "string" ||
    ("textfsm" in value &&
      value.textfsm !== null &&
      typeof value.textfsm !== "string") ||
    ("complete" in value && typeof value.complete !== "boolean")
  )
    return { errorKey: "normalizerPackageInvalid" };
  const definition: NetfactNormalizer = {
    ...("dataset_id" in value && typeof value.dataset_id === "string"
      ? { dataset_id: value.dataset_id }
      : {}),
    id: value.id,
    version: value.version,
    script: value.script,
    textfsm:
      "textfsm" in value && typeof value.textfsm === "string"
        ? value.textfsm
        : null,
    complete: "complete" in value && value.complete === true,
  };
  const issue = normalizerIssue(definition, true);
  return issue ? { errorKey: issue } : { definition };
}

export function selectedNormalizer(
  state: NormalizersState,
): NetfactNormalizer | null {
  return (
    state.catalog.normalizers.find(
      (value) => normalizerKey(value) === state.selectedKey,
    ) ?? null
  );
}

export function normalizerBindings(
  catalog: NetfactNormalizerCatalog,
  value: NetfactNormalizer,
): NetfactNormalizerBinding[] {
  return catalog.bindings.filter(
    (binding) =>
      binding.normalizer_id === value.id && binding.version === value.version,
  );
}

export function filterNormalizers(
  catalog: NetfactNormalizerCatalog,
  query: string,
): NetfactNormalizer[] {
  const needle = query.trim().toLowerCase();
  return catalog.normalizers.filter((value) =>
    [
      value.id,
      value.version,
      value.dataset_id ?? "",
      ...normalizerBindings(catalog, value).flatMap((binding) => [
        binding.profile,
        binding.format,
      ]),
    ].some((field) => field.toLowerCase().includes(needle)),
  );
}
