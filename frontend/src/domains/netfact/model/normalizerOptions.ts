import type {
  NetfactNormalizerBinding,
  NetfactNormalizerCatalog,
} from "./normalizers.js";

export interface NormalizerOption {
  format: string;
  dataset_id: string | null;
  bindings: NetfactNormalizerBinding[];
}

export function normalizerOptions(
  catalog: NetfactNormalizerCatalog,
  profile?: string | null,
  kind?: string,
): NormalizerOption[] {
  const installed = new Map(
    catalog.normalizers.map((value) => [
      JSON.stringify([value.id, value.version]),
      value,
    ]),
  );
  const formats = new Map<string, NormalizerOption>();
  for (const binding of catalog.bindings) {
    if (
      (profile && profile !== "autodetect" && binding.profile !== profile) ||
      !installed.has(JSON.stringify([binding.normalizer_id, binding.version]))
    )
      continue;
    const normalizer = installed.get(
      JSON.stringify([binding.normalizer_id, binding.version]),
    )!;
    if (kind !== undefined && (kind !== "running") !== !!normalizer.dataset_id)
      continue;
    const option = formats.get(binding.format) ?? {
      dataset_id: normalizer.dataset_id ?? null,
      format: binding.format,
      bindings: [],
    };
    option.bindings.push(binding);
    formats.set(binding.format, option);
  }
  return [...formats.values()]
    .map((option) => ({
      ...option,
      bindings: option.bindings.sort((a, b) =>
        a.profile.localeCompare(b.profile),
      ),
    }))
    .sort((a, b) => a.format.localeCompare(b.format));
}

export function normalizerOptionLabel(option: NormalizerOption): string {
  return option.bindings
    .map(
      (binding) =>
        `${binding.normalizer_id}@${binding.version} (${binding.profile})`,
    )
    .join(" · ");
}
