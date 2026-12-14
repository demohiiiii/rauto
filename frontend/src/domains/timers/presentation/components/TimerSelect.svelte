<script lang="ts">
  import PlainSelectField from "$components/fragments/PlainSelectField.svelte";
  import { currentLanguageState, tr } from "$lib/i18n.js";
  import type { StoredTimer } from "../../model/types.js";
  let {
    timers,
    value = "",
    disabled = false,
    inline = false,
    onChange,
  }: {
    timers: StoredTimer[];
    value?: string;
    disabled?: boolean;
    inline?: boolean;
    onChange: (value: string) => void;
  } = $props();
  let options = $derived.by(() => {
    $currentLanguageState;
    const rows = [
      {
        optionValue: "__none__",
        optionLabel: tr(inline ? "timerInline" : "timerManual"),
      },
      ...timers.map((timer) => ({
        optionValue: timer.id,
        optionLabel: `${timer.name} · ${timer.cron_expression} · ${timer.timezone}${timer.enabled ? "" : ` · ${tr("disabled")}`}`,
      })),
    ];
    if (value && !timers.some((timer) => timer.id === value))
      rows.push({
        optionValue: value,
        optionLabel: `${tr("timerUnavailable")} (${value})`,
      });
    return rows;
  });
</script>

<PlainSelectField
  value={value || "__none__"}
  optionRows={options}
  {disabled}
  aria-label={tr("timerSelect")}
  onValueChange={(next) => onChange(next === "__none__" ? "" : next)}
/>
