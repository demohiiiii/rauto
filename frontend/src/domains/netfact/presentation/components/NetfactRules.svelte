<script lang="ts">
  import { TimerSummary } from "$domains/timers/index.js";
  import WorkflowIcon from "@lucide/svelte/icons/workflow";
  import PlusIcon from "@lucide/svelte/icons/plus";
  import PencilIcon from "@lucide/svelte/icons/pencil";
  import PauseIcon from "@lucide/svelte/icons/pause";
  import CircleAlertIcon from "@lucide/svelte/icons/circle-alert";
  import * as Card from "$lib/components/ui/card/index.js";
  import { Button } from "$lib/components/ui/button/index.js";
  import { currentLanguageState, tr } from "$lib/i18n.js";
  import type { NetfactRule, NetfactState } from "../../model/types.js";

  let {
    state,
    onCreate,
    onEdit,
    onDisable,
  }: {
    state: NetfactState;
    onCreate: (trigger: HTMLButtonElement) => void;
    onEdit: (rule: NetfactRule, trigger: HTMLButtonElement) => void;
    onDisable: (rule: NetfactRule) => Promise<void>;
  } = $props();
  let text = $derived.by(() => {
    $currentLanguageState;
    return (key: string) => tr(key);
  });
  let busy = $derived(state.loading || state.saving);
</script>

<Card.Root
  class="min-w-0 gap-0 overflow-hidden border-border/80 py-0 shadow-sm"
  aria-labelledby="netfact-rules-title"
>
  <div
    class="flex flex-wrap items-start justify-between gap-3 px-4 py-4 sm:px-5"
  >
    <div class="min-w-0 space-y-1">
      <h2
        id="netfact-rules-title"
        tabindex="-1"
        class="flex items-center gap-2 text-sm font-semibold"
      >
        <WorkflowIcon class="size-4 text-primary" aria-hidden="true" />{text(
          "netfactRules",
        )}<span
          class="rounded-md bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground"
          >{state.rules.length}</span
        >
      </h2>
      <p class="text-xs leading-5 text-muted-foreground">
        {text("netfactRulesDescription")}
      </p>
    </div>
    <Button
      variant="outline"
      size="sm"
      class="shrink-0 text-xs"
      disabled={busy || !state.sinks.length}
      onclick={(event) => onCreate(event.currentTarget)}
      ><PlusIcon aria-hidden="true" />{text("netfactAddRule")}</Button
    >
  </div>
  {#if state.loaded && state.rules.length}
    <ul class="divide-y border-t" aria-label={text("netfactRules")}>
      {#each state.rules as rule (JSON.stringify([rule.sink_id, rule.id]))}
        <li class="grid min-w-0 gap-3 p-4 sm:px-5">
          <div class="flex flex-wrap items-center gap-2">
            <span class="break-all text-xs font-semibold">{rule.id}</span>
            <span
              class="rounded-md bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground"
              >{text(
                rule.enabled ? "netfactEnabledState" : "netfactDisabledState",
              )}</span
            >
            {#if rule.sink_id !== state.sinks[0]?.id}<span
                class="text-[10px] text-muted-foreground"
                >{text("netfactHistoricalSink")} · {rule.sink_id}</span
              >{/if}
            <div class="ml-auto flex items-center gap-1">
              <Button
                size="sm"
                variant="outline"
                class="h-7 text-xs"
                disabled={busy || rule.sink_id !== state.sinks[0]?.id}
                onclick={(event) => onEdit(rule, event.currentTarget)}
                aria-label={`${text("netfactEditRule")} ${rule.id}`}
                ><PencilIcon aria-hidden="true" />{text(
                  rule.enabled ? "netfactEdit" : "netfactEnable",
                )}</Button
              >
              {#if rule.enabled}<Button
                  size="icon-sm"
                  variant="ghost"
                  disabled={busy}
                  aria-label={`${text("netfactDisableRule")} ${rule.id}`}
                  onclick={() => onDisable(rule)}
                  ><PauseIcon class="size-3.5" aria-hidden="true" /></Button
                >{/if}
            </div>
          </div>
          <div class="flex flex-wrap gap-1.5 text-[10px] text-muted-foreground">
            {#each rule.selector.groups as group (group)}<span
                class="rounded-md border bg-muted/20 px-2 py-1"
                >{text("netfactRuleGroup")} · {group}</span
              >{/each}
            {#each rule.selector.labels as label (label)}<span
                class="rounded-md border bg-muted/20 px-2 py-1"
                >{text("netfactRuleLabel")} · {label}</span
              >{/each}
            {#each [{ label: "netfactVendorRegex", value: rule.selector.vendor_regex }, { label: "netfactModelRegex", value: rule.selector.model_regex }, { label: "netfactVersionRegex", value: rule.selector.version_regex }] as field (field.label)}
              {#if field.value}<span
                  class="min-w-0 max-w-full break-all rounded-md border bg-muted/20 px-2 py-1"
                  >{text(field.label)} · <code>{field.value}</code></span
                >{/if}
            {/each}
          </div>
          <div
            class="flex flex-wrap items-center gap-x-4 gap-y-1 text-[11px] text-muted-foreground"
          >
            <span
              >{text("netfactRuleMatched")}
              <strong class="font-medium tabular-nums text-foreground"
                >{rule.matched_count}</strong
              ></span
            >
            <span
              >{text("netfactRuleEffective")}
              <strong class="font-medium tabular-nums text-primary"
                >{rule.effective_count}</strong
              ></span
            >
            <code class="ml-auto break-all">{rule.format}</code>
          </div>
          <TimerSummary timers={state.timers} value={rule.timer_id} />
          {#if rule.conflict_count}<p
              role="alert"
              class="flex items-start gap-2 text-[11px] leading-5 text-destructive"
            >
              <CircleAlertIcon
                class="mt-0.5 size-3.5 shrink-0"
                aria-hidden="true"
              />{text("netfactRuleConflicts")} · {rule.conflict_count} · {text(
                "netfactRuleConflictHint",
              )}
            </p>{/if}
        </li>
      {/each}
    </ul>
  {:else if state.loaded}
    <p class="border-t px-5 py-4 text-xs leading-6 text-muted-foreground">
      {text("netfactRulesEmpty")}
    </p>
  {/if}
</Card.Root>
