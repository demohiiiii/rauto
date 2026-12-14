<script lang="ts">
  import ClockIcon from "@lucide/svelte/icons/clock";
  import { currentLanguageState, tr } from "$lib/i18n.js";
  import type { StoredTimer } from "../../model/types.js";
  let { timers, value }: { timers: StoredTimer[]; value?: string | null } =
    $props();
  let label = $derived.by(() => {
    $currentLanguageState;
    if (!value) return tr("timerManual");
    const timer = timers.find((timer) => timer.id === value);
    if (!timer) return tr("timerUnavailable");
    return `${timer.name} · ${timer.cron_expression} · ${timer.timezone}${timer.enabled ? "" : ` · ${tr("disabled")}`}`;
  });
</script>

<span
  class="flex min-w-0 items-center gap-1.5 text-[10px] text-muted-foreground"
  title={label}
>
  <ClockIcon class="size-3 shrink-0" aria-hidden="true" /><span class="truncate"
    >{label}</span
  >
</span>
