<script lang="ts">
  import NetworkIcon from "@lucide/svelte/icons/network";
  import ArrowRightIcon from "@lucide/svelte/icons/arrow-right";
  import LayersIcon from "@lucide/svelte/icons/layers";
  import LockKeyholeIcon from "@lucide/svelte/icons/lock-keyhole";
  import ServerIcon from "@lucide/svelte/icons/server";
  import PackageIcon from "@lucide/svelte/icons/package";
  import HardDriveIcon from "@lucide/svelte/icons/hard-drive";
  import Clock3Icon from "@lucide/svelte/icons/clock-3";
  import RefreshCwIcon from "@lucide/svelte/icons/refresh-cw";
  import PlusIcon from "@lucide/svelte/icons/plus";
  import * as Card from "$lib/components/ui/card/index.js";
  import { Button } from "$lib/components/ui/button/index.js";
  import { Skeleton } from "$lib/components/ui/skeleton/index.js";
  import WorkspaceActionHeader from "$components/fragments/WorkspaceActionHeader.svelte";
  import { currentLanguageState, tr } from "$lib/i18n.js";
  import { cn } from "$lib/utils.js";
  import type { NetfactState } from "../../model/types.js";
  import type { NetfactOverview } from "../../model/overview.js";
  import {
    formatNetfactBytes,
    formatNetfactTime,
    healthLabels,
  } from "../netfactPresentation.js";

  let {
    state,
    overview,
    onRefresh,
    onCreate,
  }: {
    state: NetfactState;
    overview: NetfactOverview;
    onRefresh: () => void | Promise<void>;
    onCreate: (trigger: HTMLButtonElement) => void;
  } = $props();
  let busy = $derived(state.loading || state.saving);
  let text = $derived.by(() => {
    $currentLanguageState;
    return (key: string) => tr(key);
  });
  let agentId = $derived(
    overview.status?.agent_id ||
      (overview.sink?.auth?.mode === "none"
        ? overview.sink.auth.agent_id
        : overview.sink?.auth?.username),
  );
</script>

<Card.Root
  class="workspace-panel-enter gap-0 overflow-hidden border-border/80 py-0 shadow-sm"
  aria-labelledby="netfact-page-title"
>
  <WorkspaceActionHeader
    title={text("netfactTitle")}
    titleId="netfact-page-title"
    description={text("netfactPageDescription")}
    icon={NetworkIcon}
  >
    {#snippet actions()}
      <Button
        type="button"
        variant="outline"
        size="sm"
        disabled={busy}
        onclick={onRefresh}
      >
        <RefreshCwIcon
          class={cn("size-3.5", state.loading && "motion-safe:animate-spin")}
          aria-hidden="true"
        />
        {text("netfactRefresh")}
      </Button>
      <Button
        type="button"
        size="sm"
        disabled={busy || !overview.sink || !overview.enabledConnections.length}
        onclick={(event) => onCreate(event.currentTarget)}
      >
        <PlusIcon data-icon="inline-start" aria-hidden="true" />{text(
          "netfactAddBinding",
        )}
      </Button>
    {/snippet}
  </WorkspaceActionHeader>

  {#if !state.loaded && !state.error}
    <div
      class="grid gap-4 p-5"
      aria-label={text("netfactLoading")}
      aria-busy="true"
    >
      <Skeleton class="h-20 w-full rounded-lg" />
      <div class="grid grid-cols-2 gap-4 sm:grid-cols-4">
        {#each [0, 1, 2, 3] as index (index)}<Skeleton
            class="h-16 rounded-lg"
          />{/each}
      </div>
    </div>
  {:else if overview.sink}
    {@const sink = overview.sink}
    <div class="grid gap-4 p-4 sm:p-5">
      <div class="flex flex-wrap items-center justify-between gap-2">
        <div
          class="flex items-center gap-2 text-xs font-medium text-muted-foreground"
        >
          <span class="relative flex size-2" aria-hidden="true"
            ><span
              class={cn(
                "inline-flex size-2 rounded-full",
                overview.health === "attention"
                  ? "bg-amber-500"
                  : overview.health === "registered"
                    ? "bg-primary"
                    : "bg-muted-foreground/60",
              )}
            ></span></span
          >
          <span
            class={cn(
              overview.health === "attention" &&
                "text-amber-700 dark:text-amber-400",
              overview.health === "registered" && "text-primary",
            )}>{text(healthLabels[overview.health])}</span
          >
        </div>
        <span
          class="inline-flex items-center gap-1.5 rounded-md bg-muted/60 px-2 py-1 text-[11px] text-muted-foreground"
          ><LockKeyholeIcon class="size-3" aria-hidden="true" />{text(
            "netfactStartupBound",
          )}</span
        >
      </div>
      <div
        class="grid min-w-0 items-center gap-3 rounded-lg border border-border/80 bg-muted/10 p-3 sm:grid-cols-[minmax(0,0.8fr)_auto_minmax(0,1.2fr)] sm:gap-4 sm:p-4"
      >
        <div class="flex min-w-0 items-center gap-3">
          <span
            class="flex size-10 shrink-0 items-center justify-center rounded-lg border bg-card text-muted-foreground"
            ><ServerIcon class="size-[18px]" aria-hidden="true" /></span
          >
          <div class="min-w-0">
            <p class="text-[11px] text-muted-foreground">
              {text("netfactSource")}
            </p>
            <p class="truncate text-sm font-semibold" title={agentId}>
              {agentId || text("netfactLocalAgent")}
            </p>
          </div>
        </div>
        <div
          class="hidden items-center gap-2 text-muted-foreground/60 sm:flex"
          aria-hidden="true"
        >
          <span class="h-px w-5 bg-border"></span><span
            class="font-mono text-[10px]">gRPC</span
          ><ArrowRightIcon class="size-3.5" />
        </div>
        <div
          class="flex min-w-0 items-center justify-between gap-3 border-t pt-3 sm:border-t-0 sm:pt-0"
        >
          <div class="flex min-w-0 items-center gap-3">
            <span
              class="flex size-10 shrink-0 items-center justify-center rounded-lg border border-primary/15 bg-primary/5 text-primary"
              ><NetworkIcon class="size-[18px]" aria-hidden="true" /></span
            >
            <div class="min-w-0">
              <p class="text-[11px] text-muted-foreground">
                {text("netfactPlatform")}
              </p>
              <p
                class="truncate font-mono text-xs font-medium"
                title={sink.endpoint}
              >
                {sink.endpoint}
              </p>
            </div>
          </div>
          <span
            class="inline-flex max-w-[40%] shrink-0 items-center gap-1.5 rounded-md border border-primary/15 bg-primary/5 px-2.5 py-1.5 text-xs font-semibold text-primary"
            title={`${text("netfactSpace")}: ${sink.space_id}`}
            ><LayersIcon class="size-3.5 shrink-0" aria-hidden="true" /><span
              class="truncate">{sink.space_id}</span
            ></span
          >
        </div>
      </div>
    </div>
    <dl
      class="grid grid-cols-2 divide-x divide-border/70 border-t border-border/80 bg-muted/[0.12] sm:grid-cols-4"
    >
      <div
        class="min-w-0 space-y-2 border-b border-border/70 p-4 sm:border-b-0 sm:px-5"
      >
        <dt class="flex items-center gap-2 text-xs text-muted-foreground">
          <ServerIcon class="size-3.5" aria-hidden="true" />{text(
            "netfactActiveBindings",
          )}
        </dt>
        <dd class="flex items-baseline gap-2">
          <span class="text-2xl font-semibold tracking-tight tabular-nums"
            >{overview.enabled}</span
          ><span class="text-[11px] text-muted-foreground"
            >/ {overview.total}</span
          >
        </dd>
      </div>
      <div
        class="min-w-0 space-y-2 border-b border-border/70 p-4 sm:border-b-0 sm:px-5"
      >
        <dt class="flex items-center gap-2 text-xs text-muted-foreground">
          <PackageIcon class="size-3.5" aria-hidden="true" />{text(
            "netfactPendingReportsShort",
          )}
        </dt>
        <dd class="text-2xl font-semibold tracking-tight tabular-nums">
          {overview.status?.pending_reports ?? "—"}
        </dd>
      </div>
      <div class="min-w-0 space-y-2 p-4 sm:px-5">
        <dt class="flex items-center gap-2 text-xs text-muted-foreground">
          <HardDriveIcon class="size-3.5" aria-hidden="true" />{text(
            "netfactQueueSize",
          )}
        </dt>
        <dd class="text-2xl font-semibold tracking-tight tabular-nums">
          {overview.status
            ? formatNetfactBytes(overview.status.pending_bytes)
            : "—"}
        </dd>
      </div>
      <div class="min-w-0 space-y-2 p-4 sm:px-5">
        <dt class="flex items-center gap-2 text-xs text-muted-foreground">
          <Clock3Icon class="size-3.5" aria-hidden="true" />{text(
            "netfactLastPublished",
          )}
        </dt>
        <dd
          class="pt-1 text-lg font-semibold tracking-tight tabular-nums"
          title={formatNetfactTime(
            overview.status?.last_published_at_ms,
            $currentLanguageState,
          )}
        >
          {formatNetfactTime(
            overview.status?.last_published_at_ms,
            $currentLanguageState,
            true,
          )}
        </dd>
      </div>
    </dl>
  {:else if state.loaded}
    <div class="grid gap-4 p-5 sm:grid-cols-[auto_minmax(0,1fr)] sm:p-6">
      <div
        class="flex size-12 items-center justify-center rounded-xl border border-dashed bg-muted/20 text-muted-foreground"
      >
        <NetworkIcon class="size-5" aria-hidden="true" />
      </div>
      <div class="min-w-0 space-y-3">
        <div class="space-y-1">
          <h2 class="font-semibold">{text("netfactConfigureTitle")}</h2>
          <p class="text-sm leading-6 text-muted-foreground">
            {text("netfactNotConfigured")}
          </p>
        </div>
        <div class="rounded-lg border bg-muted/20 px-3.5 py-3">
          <p
            class="mb-2 text-[10px] font-medium uppercase tracking-wider text-muted-foreground"
          >
            {text("netfactStartupExample")}
          </p>
          <code class="block break-all text-xs leading-6"
            >rauto web --netfact-endpoint http://127.0.0.1:50051 --netfact-space
            east</code
          >
        </div>
      </div>
    </div>
  {/if}
</Card.Root>
