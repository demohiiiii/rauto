import { downloadBlob } from "$lib/ui.js";
import type { NetfactNormalizer } from "../model/normalizers.js";

export function exportNormalizer(definition: NetfactNormalizer): void {
  const filename = `${definition.id}-${definition.version}`.replace(
    /[^a-zA-Z0-9._-]/g,
    "_",
  );
  downloadBlob(
    new Blob([JSON.stringify(definition, null, 2) + "\n"], {
      type: "application/json",
    }),
    `${filename}.json`,
  );
}
