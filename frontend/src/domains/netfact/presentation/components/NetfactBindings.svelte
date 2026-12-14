<script lang="ts">
  import { TimerSummary } from "$domains/timers/index.js";
  import PlayIcon from "@lucide/svelte/icons/play";
  import SearchIcon from "@lucide/svelte/icons/search";
  import ServerIcon from "@lucide/svelte/icons/server";
  import TerminalIcon from "@lucide/svelte/icons/terminal";
  import PlusIcon from "@lucide/svelte/icons/plus";
  import PencilIcon from "@lucide/svelte/icons/pencil";
  import UnlinkIcon from "@lucide/svelte/icons/unlink";
  import Link2Icon from "@lucide/svelte/icons/link-2";
  import ArrowUpRightIcon from "@lucide/svelte/icons/arrow-up-right";
  import * as Card from "$lib/components/ui/card/index.js";
  import { Button } from "$lib/components/ui/button/index.js";
  import { Input } from "$lib/components/ui/input/index.js";
  import { Skeleton } from "$lib/components/ui/skeleton/index.js";
  import { currentLanguageState, tr } from "$lib/i18n.js";
  import { cn } from "$lib/utils.js";
  import type {
    NetfactBinding,
    NetfactBindingFilter,
    NetfactState,
  } from "../../model/types.js";
  import type { NetfactOverview } from "../../model/overview.js";

  let {
    state,
    overview,
    onQuery,
    onFilter,
    onClear,
    onCreate,
    onEdit,
    onDisable,
    onCollect,
  }: {
    state: NetfactState;
    overview: NetfactOverview;
    onQuery: (query: string) => void;
    onFilter: (filter: NetfactBindingFilter) => void;
    onClear: () => void;
    onCreate: (trigger: HTMLButtonElement) => void;
    onEdit: (binding: NetfactBinding, trigger: HTMLButtonElement) => void;
    onCollect: (binding: NetfactBinding) => Promise<void>;
    onDisable: (binding: NetfactBinding) => Promise<void>;
  } = $props();
  let text = $derived.by(() => {
    $currentLanguageState;
    return (key: string) => tr(key);
  });
  let busy = $derived(state.loading || state.saving);
  let filters = $derived([
    {
      value: "all" as const,
      label: text("netfactFilterAll"),
      count: state.bindings.length,
    },
    {
      value: "enabled" as const,
      label: text("netfactEnabledState"),
      count: overview.enabledCount,
    },
    {
      value: "disabled" as const,
      label: text("netfactDisabledState"),
      count: overview.disabledCount,
    },
  ]);
</script>

<Card.Root
  class="workspace-panel-enter min-w-0 gap-0 overflow-hidden border-border/80 py-0 shadow-sm"
  aria-labelledby="netfact-bindings-title"
>
  <div
    class="flex flex-wrap items-start justify-between gap-3 px-4 py-4 sm:px-5"
  >
    <div class="space-y-1">
      <h2
        id="netfact-bindings-title"
        tabindex="-1"
        class="flex items-center gap-2 text-sm font-semibold"
      >
        {text("netfactBindings")}<span
          class="rounded-md bg-muted px-1.5 py-0.5 text-[10px] font-medium tabular-nums text-muted-foreground"
          >{state.bindings.length}</span
        >
      </h2>
      <p class="text-xs text-muted-foreground">
        {text("netfactBindingsDescription")}
      </p>
    </div>
    <a
      href="/app/inventory"
      class="inline-flex items-center gap-1 rounded-md text-xs text-muted-foreground outline-none transition-colors hover:text-primary focus-visible:ring-2 focus-visible:ring-ring"
      >{text("netfactManageDevices")}<ArrowUpRightIcon
        class="size-3"
        aria-hidden="true"
      /></a
    >
  </div>
  <div
    class="flex flex-col gap-3 border-y border-border/80 bg-muted/10 p-3 sm:px-5"
  >
    <div class="relative">
      <SearchIcon
        class="pointer-events-none absolute left-3 top-1/2 size-3.5 -translate-y-1/2 text-muted-foreground"
        aria-hidden="true"
      /><Input
        class="h-9 bg-card pl-9 text-xs shadow-none"
        type="search"
        aria-label={text("netfactSearch")}
        placeholder={text("netfactSearch")}
        value={state.query}
        oninput={(event) => onQuery(event.currentTarget.value)}
      />
    </div>
    <div
      class="flex flex-wrap items-center gap-1"
      role="group"
      aria-label={text("netfactFilterLabel")}
    >
      {#each filters as filter (filter.value)}
        <button
          type="button"
          class={cn(
            "inline-flex min-h-8 items-center gap-2 rounded-md border border-transparent px-2.5 text-xs font-medium outline-none transition-colors focus-visible:ring-2 focus-visible:ring-ring",
            state.bindingFilter === filter.value
              ? "border-border bg-card text-foreground shadow-xs"
              : "text-muted-foreground hover:bg-muted/70 hover:text-foreground",
          )}
          aria-pressed={state.bindingFilter === filter.value}
          onclick={() => onFilter(filter.value)}
          >{filter.label}<span
            class={cn(
              "text-[10px] tabular-nums",
              state.bindingFilter === filter.value
                ? "text-primary"
                : "text-muted-foreground/70",
            )}>{filter.count}</span
          ></button
        >
      {/each}
    </div>
  </div>

  {#if !state.loaded && !state.error}
    <div
      class="grid gap-5 p-5"
      aria-busy="true"
      aria-label={text("netfactLoading")}
    >
      {#each [0, 1, 2] as index (index)}<div class="flex items-center gap-3">
          <Skeleton class="size-10 shrink-0 rounded-lg" />
          <div class="grid w-full gap-2">
            <Skeleton class="h-4 w-1/2" /><Skeleton class="h-3 w-3/4" />
          </div>
        </div>{/each}
    </div>
  {:else if !state.loaded}
    <p class="p-5 text-xs text-muted-foreground">{text("netfactLoadFailed")}</p>
  {:else if overview.filteredBindings.length}
    <div
      class="hidden grid-cols-[minmax(0,1fr)_minmax(0,1fr)_auto] gap-4 border-b bg-muted/10 px-5 py-2.5 text-[10px] font-medium uppercase tracking-wider text-muted-foreground md:grid"
    >
      <span>{text("netfactDeviceMapping")}</span><span
        >{text("netfactCollection")}</span
      ><span class="w-[10.5rem] text-right">{text("netfactActions")}</span>
    </div>
    <ul class="divide-y divide-border/70" aria-label={text("netfactBindings")}>
      {#each overview.filteredBindings as binding (JSON.stringify( [binding.sink_id, binding.connection_name, binding.kind] ))}
        <li
          class="group grid min-w-0 gap-3 px-4 py-4 transition-colors hover:bg-muted/15 sm:px-5 md:grid-cols-[minmax(0,1fr)_minmax(0,1fr)_auto] md:items-center md:gap-4"
        >
          <div class="flex min-w-0 items-start gap-3">
            <span
              class={cn(
                "mt-0.5 flex size-9 shrink-0 items-center justify-center rounded-lg border",
                binding.enabled
                  ? "border-primary/15 bg-primary/5 text-primary"
                  : "border-border/70 bg-muted/25 text-muted-foreground",
              )}><ServerIcon class="size-4" aria-hidden="true" /></span
            >
            <div class="min-w-0 space-y-1.5">
              <div class="flex flex-wrap items-center gap-2">
                <h3
                  class="truncate text-sm font-semibold"
                  title={binding.connection_name}
                >
                  {binding.connection_name}
                </h3>
                <span
                  class={cn(
                    "inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-[10px] font-medium",
                    binding.enabled
                      ? "bg-primary/8 text-primary"
                      : "bg-muted text-muted-foreground",
                  )}
                  ><span
                    class={cn(
                      "size-1 rounded-full",
                      binding.enabled ? "bg-primary" : "bg-muted-foreground/50",
                    )}
                    aria-hidden="true"
                  ></span>{text(
                    binding.enabled
                      ? "netfactEnabledState"
                      : "netfactDisabledState",
                  )}</span
                >
              </div>
              <p
                class="truncate font-mono text-[11px] text-muted-foreground"
                title={`${text("netfactDeviceId")}: ${binding.device_id}`}
              >
                {binding.device_id}
              </p>
              {#if binding.sink_id !== overview.sink?.id}<p
                  class="truncate text-[10px] text-muted-foreground"
                >
                  {text("netfactHistoricalSink")} · {binding.sink_id}
                </p>{/if}
            </div>
          </div>
          <div class="min-w-0 space-y-1.5 pl-12 md:pl-0">
            <p class="flex min-w-0 items-center gap-1.5 text-xs">
              <TerminalIcon
                class="size-3 shrink-0 text-muted-foreground"
                aria-hidden="true"
              /><code
                class="truncate"
                title={binding.command || text("netfactAutomatic")}
                >{binding.command || text("netfactAutomatic")}</code
              >
            </p>
            <p
              class="truncate font-mono text-[10px] text-muted-foreground"
              title={binding.format}
            >
              {binding.format}
            </p>
            {#if binding.dataset_id}<p
                class="truncate font-mono text-[11px] text-muted-foreground"
              >
                {binding.dataset_id}
              </p>{/if}
            <TimerSummary timers={state.timers} value={binding.timer_id} />
            <p class="truncate text-[10px] text-muted-foreground">
              {binding.profile ||
                text("netfactAutoProfile")}{#if binding.mode}<span
                  class="px-1.5 text-border"
                  aria-hidden="true">/</span
                >{binding.mode}{/if}
            </p>
          </div>
          <div
            class="flex items-center justify-end gap-1 pl-12 md:w-[10.5rem] md:pl-0"
          >
            {#if binding.enabled}<Button
                type="button"
                variant="ghost"
                size="icon-sm"
                disabled={busy || binding.sink_id !== overview.sink?.id}
                title={text("netfactCollectNow")}
                aria-label={`${text("netfactCollectNow")} ${binding.connection_name} ${binding.kind}`}
                onclick={() => onCollect(binding)}
                ><PlayIcon class="size-3.5" aria-hidden="true" /></Button
              >{/if}
            <Button
              type="button"
              variant="outline"
              size="sm"
              class="h-8 gap-1.5 px-2.5 text-xs shadow-none"
              disabled={busy || binding.sink_id !== overview.sink?.id}
              onclick={(event) => onEdit(binding, event.currentTarget)}
              >{#if binding.enabled}<PencilIcon
                  class="size-3"
                  aria-hidden="true"
                />{:else}<Link2Icon
                  class="size-3"
                  aria-hidden="true"
                />{/if}{text(
                binding.enabled ? "netfactEdit" : "netfactEnable",
              )}</Button
            >
            {#if binding.enabled}<Button
                type="button"
                variant="ghost"
                size="icon-sm"
                class="size-8 text-muted-foreground hover:bg-destructive/5 hover:text-destructive"
                disabled={busy}
                title={text("netfactUnbind")}
                aria-label={`${text("netfactUnbind")} ${binding.connection_name}`}
                onclick={() => onDisable(binding)}
                ><UnlinkIcon class="size-3.5" aria-hidden="true" /></Button
              >{/if}
          </div>
        </li>
      {/each}
    </ul>
    <div
      class="flex flex-wrap items-center justify-between gap-2 border-t border-border/80 bg-muted/10 px-4 py-3 text-[11px] text-muted-foreground sm:px-5"
    >
      <span
        >{text("netfactShowing")}
        <span class="font-medium text-foreground"
          >{overview.filteredBindings.length}</span
        >
        / {state.bindings.length}</span
      ><span class="inline-flex items-center gap-1.5"
        ><span class="size-1.5 rounded-full bg-primary/60" aria-hidden="true"
        ></span>{text("netfactFutureCaptures")}</span
      >
    </div>
  {:else}
    <div
      class="flex min-h-72 flex-col items-center justify-center gap-4 px-6 py-10 text-center"
    >
      <div
        class="relative flex size-16 items-center justify-center rounded-2xl border border-dashed border-primary/25 bg-primary/[0.035] text-primary"
      >
        {#if state.bindings.length}<SearchIcon
            class="size-6"
            strokeWidth={1.5}
            aria-hidden="true"
          />{:else}<Link2Icon
            class="size-6"
            strokeWidth={1.5}
            aria-hidden="true"
          /><span
            class="absolute -right-1 -bottom-1 flex size-6 items-center justify-center rounded-full border-2 border-card bg-primary text-primary-foreground"
            ><PlusIcon class="size-3" aria-hidden="true" /></span
          >{/if}
      </div>
      <div class="max-w-xs space-y-1.5">
        <h3 class="text-sm font-semibold">
          {text(
            state.bindings.length ? "netfactNoMatches" : "netfactNoBindings",
          )}
        </h3>
        <p class="text-xs leading-6 text-muted-foreground">
          {text(
            state.bindings.length
              ? "netfactNoMatchesHint"
              : !overview.sink
                ? "netfactConfigureFirst"
                : !overview.enabledConnections.length
                  ? "netfactSaveDeviceFirst"
                  : "netfactEmptyHint",
          )}
        </p>
      </div>
      {#if state.bindings.length}<Button
          type="button"
          variant="outline"
          size="sm"
          onclick={onClear}>{text("netfactClearFilters")}</Button
        >{:else if overview.sink && overview.enabledConnections.length}<Button
          type="button"
          variant="outline"
          size="sm"
          disabled={busy}
          onclick={(event) => onCreate(event.currentTarget)}
          ><PlusIcon class="size-3.5" aria-hidden="true" />{text(
            "netfactAddFirst",
          )}</Button
        >{:else if overview.sink}<Button
          href="/app/inventory"
          variant="outline"
          size="sm"
          >{text("netfactManageDevices")}<ArrowUpRightIcon
            class="size-3.5"
            aria-hidden="true"
          /></Button
        >{/if}
    </div>
  {/if}
</Card.Root>
