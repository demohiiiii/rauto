<script lang="ts">
  import ActivityIcon from "@lucide/svelte/icons/activity";
  import CircleCheckIcon from "@lucide/svelte/icons/circle-check";
  import Clock3Icon from "@lucide/svelte/icons/clock-3";
  import CircleAlertIcon from "@lucide/svelte/icons/circle-alert";
  import ChevronRightIcon from "@lucide/svelte/icons/chevron-right";
  import ArrowUpRightIcon from "@lucide/svelte/icons/arrow-up-right";
  import * as Card from "$lib/components/ui/card/index.js";
  import { Button } from "$lib/components/ui/button/index.js";
  import { Input } from "$lib/components/ui/input/index.js";
  import { currentLanguageState, tr } from "$lib/i18n.js";
  import { cn } from "$lib/utils.js";
  import type { NetfactOverview } from "../../model/overview.js";
  import type { NetfactDelivery as NetfactDeliveryRecord } from "../../model/types.js";
  import {
    formatNetfactBytes,
    formatNetfactTime,
    healthLabels,
    netfactReasonText,
  } from "../netfactPresentation.js";

  let {
    overview,
    refreshedAt,
    deliveries,
    busy,
    onRetry,
    onDiscard,
  }: {
    overview: NetfactOverview;
    refreshedAt: number | null;
    deliveries: NetfactDeliveryRecord[];
    busy: boolean;
    onRetry: (id: number) => Promise<void>;
    onDiscard: (id: number, reason: string) => Promise<void>;
  } = $props();
  let discardReasons = $state<Record<number, string>>({});
  let text = $derived.by(() => {
    $currentLanguageState;
    return (key: string) => tr(key);
  });
  let timeline = $derived([
    {
      label: text("netfactLastPublished"),
      timestamp: overview.status?.last_published_at_ms,
      icon: CircleCheckIcon,
    },
    {
      label: text("netfactLastAck"),
      timestamp: overview.status?.last_ack_at_ms,
      icon: CircleCheckIcon,
    },
    {
      label: text("netfactOldestPending"),
      timestamp: overview.status?.oldest_pending_at_ms,
      icon: Clock3Icon,
    },
  ]);
</script>

<aside
  class="grid min-w-0 content-start gap-4 sm:grid-cols-2 xl:grid-cols-1"
  aria-label={text("netfactDeliveryStatus")}
>
  <Card.Root
    class="workspace-panel-enter min-w-0 gap-0 overflow-hidden border-border/80 py-0 shadow-sm"
  >
    <div
      class="flex items-center justify-between border-b border-border/80 px-4 py-4"
    >
      <h2 class="flex items-center gap-2 text-sm font-semibold">
        <ActivityIcon class="size-4 text-primary" aria-hidden="true" />{text(
          "netfactDeliveryStatus",
        )}
      </h2>
      <span class="text-[10px] text-muted-foreground"
        >{text("netfactSnapshot")}</span
      >
    </div>
    <div class="space-y-5 p-4">
      <div class="space-y-2">
        <div class="flex items-center gap-2">
          {#if overview.health === "attention"}<CircleAlertIcon
              class="size-4 text-amber-600 dark:text-amber-400"
              aria-hidden="true"
            />{:else if overview.health === "registered"}<CircleCheckIcon
              class="size-4 text-primary"
              aria-hidden="true"
            />{:else}<Clock3Icon
              class="size-4 text-muted-foreground"
              aria-hidden="true"
            />{/if}
          <p class="text-sm font-medium">
            {text(healthLabels[overview.health])}
          </p>
        </div>
        <p class="text-xs leading-6 text-muted-foreground">
          {overview.status?.reason
            ? netfactReasonText(overview.status.reason)
            : text(
                overview.health === "registered"
                  ? "netfactRegisteredHint"
                  : overview.health === "unconfigured"
                    ? "netfactConfigureFirst"
                    : "netfactWaitingHint",
              )}
        </p>
        {#if overview.status?.reason}<code
            class="inline-block max-w-full break-all rounded-md border border-amber-500/15 bg-amber-500/5 px-2 py-1 text-[10px] text-amber-700 dark:text-amber-400"
            >{overview.status.reason}</code
          >{/if}
      </div>

      <div class="space-y-4 border-t border-border/70 pt-4">
        <div class="flex items-center justify-between">
          <h3 class="text-xs font-medium">{text("netfactQueueCapacity")}</h3>
          <span class="text-[10px] text-muted-foreground"
            >{text("netfactLocalQueue")}</span
          >
        </div>
        {#if overview.sink && overview.status}
          <div class="space-y-2">
            <div class="flex items-center justify-between gap-2 text-[11px]">
              <span class="text-muted-foreground"
                >{text("netfactPendingReportsShort")}</span
              ><span class="font-mono tabular-nums"
                >{overview.status.pending_reports}<span
                  class="text-muted-foreground/70"
                >
                  / {overview.sink.max_pending_reports}</span
                ></span
              >
            </div>
            <div
              class="h-1.5 overflow-hidden rounded-full bg-muted"
              role="progressbar"
              aria-label={text("netfactPendingReportsShort")}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={Math.round(overview.queueCountPercentage)}
            >
              <div
                class={cn(
                  "h-full rounded-full transition-[width] duration-300 motion-reduce:transition-none",
                  overview.queueCountPercentage >= 80
                    ? "bg-amber-500"
                    : "bg-primary/75",
                )}
                style:width={`${overview.queueCountPercentage}%`}
              ></div>
            </div>
          </div>
          <div class="space-y-2">
            <div class="flex items-center justify-between gap-2 text-[11px]">
              <span class="text-muted-foreground"
                >{text("netfactQueueSize")}</span
              ><span class="font-mono tabular-nums"
                >{formatNetfactBytes(overview.status.pending_bytes)}<span
                  class="text-muted-foreground/70"
                >
                  / {formatNetfactBytes(overview.sink.max_pending_bytes)}</span
                ></span
              >
            </div>
            <div
              class="h-1.5 overflow-hidden rounded-full bg-muted"
              role="progressbar"
              aria-label={text("netfactQueueSize")}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={Math.round(overview.queueBytesPercentage)}
            >
              <div
                class={cn(
                  "h-full rounded-full transition-[width] duration-300 motion-reduce:transition-none",
                  overview.queueBytesPercentage >= 80
                    ? "bg-amber-500"
                    : "bg-primary/75",
                )}
                style:width={`${overview.queueBytesPercentage}%`}
              ></div>
            </div>
          </div>
        {:else}<p class="text-xs text-muted-foreground">
            {text("netfactNoStatus")}
          </p>{/if}
      </div>

      {#if overview.sink}
        <details class="group border-t border-border/70 pt-3">
          <summary
            class="flex cursor-pointer list-none items-center justify-between rounded-md py-1 text-xs font-medium outline-none focus-visible:ring-2 focus-visible:ring-ring"
            >{text("netfactSessionDetails")}<ChevronRightIcon
              class="size-3.5 text-muted-foreground transition-transform group-open:rotate-90 motion-reduce:transition-none"
              aria-hidden="true"
            /></summary
          >
          <dl class="mt-3 grid gap-3 rounded-md bg-muted/30 p-3 text-[11px]">
            {#each [{ label: text("netfactSink"), value: overview.sink.id }, { label: text("netfactAgentId"), value: overview.status?.agent_id }, { label: text("netfactSession"), value: overview.status?.session_id }] as item (item.label)}<div
                class="grid gap-1"
              >
                <dt class="text-muted-foreground">{item.label}</dt>
                <dd class="break-all font-mono">{item.value || "—"}</dd>
              </div>{/each}
          </dl>
        </details>
      {/if}
    </div>
    <div
      class="border-t border-border/80 bg-muted/10 px-4 py-3 text-[10px] text-muted-foreground"
    >
      {text("netfactLastRefreshed")} ·
      <time>{formatNetfactTime(refreshedAt, $currentLanguageState, true)}</time>
    </div>
  </Card.Root>

  <Card.Root
    class="workspace-panel-enter min-w-0 gap-0 overflow-hidden border-border/80 py-0 shadow-sm"
  >
    <div class="border-b border-border/80 px-4 py-4">
      <h2 class="flex items-center gap-2 text-sm font-semibold">
        <Clock3Icon
          class="size-4 text-muted-foreground"
          aria-hidden="true"
        />{text("netfactDeliveryRecords")}
      </h2>
    </div>
    <div class="p-4">
      <ol class="grid gap-0">
        {#each timeline as item, index (item.label)}<li
            class="relative flex min-w-0 gap-3 pb-5 last:pb-0"
          >
            {#if index < timeline.length - 1}<span
                class="absolute top-5 bottom-0 left-[9px] w-px bg-border"
                aria-hidden="true"
              ></span>{/if}<span
              class={cn(
                "relative mt-0.5 flex size-5 shrink-0 items-center justify-center rounded-full bg-card",
                item.timestamp != null
                  ? "text-primary"
                  : "text-muted-foreground/40",
              )}><item.icon class="size-3.5" aria-hidden="true" /></span
            >
            <div class="min-w-0 space-y-1">
              <p class="text-xs font-medium">{item.label}</p>
              <p class="text-[11px] tabular-nums text-muted-foreground">
                {item.timestamp != null
                  ? formatNetfactTime(item.timestamp, $currentLanguageState)
                  : text("netfactNoRecord")}
              </p>
            </div>
          </li>{/each}
      </ol>
    </div>
    <div class="grid gap-3 border-t border-border/80 p-4">
      <h3 class="text-xs font-medium">{text("netfactRecentDeliveries")}</h3>
      {#if deliveries.length === 0}
        <p class="text-xs text-muted-foreground">
          {text("netfactNoDeliveries")}
        </p>
      {:else}
        {#each deliveries as delivery (delivery.id)}
          <article
            class="grid min-w-0 gap-2 rounded-md border border-border/70 bg-muted/10 p-3"
          >
            <div class="flex flex-wrap items-center justify-between gap-2">
              <span class="break-all font-mono text-[11px]"
                >#{delivery.id} · {delivery.device_id}</span
              >
            </div>
            <p class="break-all text-[10px] text-muted-foreground">
              {delivery.reason ||
                delivery.report_id ||
                text("netfactNoDeliveryReason")}
            </p>
            {#if delivery.state === "blocked"}
              <div class="grid grid-cols-2 gap-2">
                <Input
                  class="col-span-2 h-8 bg-card text-xs"
                  maxlength={256}
                  aria-label={text("netfactDiscardReason")}
                  placeholder={text("netfactDiscardReason")}
                  value={discardReasons[delivery.id] ?? ""}
                  oninput={(event) =>
                    (discardReasons = {
                      ...discardReasons,
                      [delivery.id]: event.currentTarget.value,
                    })}
                />
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  class="h-8 text-xs"
                  disabled={busy}
                  onclick={() => void onRetry(delivery.id)}
                >
                  {text("netfactRetryDelivery")}
                </Button>
                <Button
                  type="button"
                  variant="destructive"
                  size="sm"
                  class="h-8 text-xs"
                  disabled={busy || !(discardReasons[delivery.id] ?? "").trim()}
                  onclick={() =>
                    void onDiscard(
                      delivery.id,
                      discardReasons[delivery.id] ?? "",
                    )}
                >
                  {text("netfactDiscardDelivery")}
                </Button>
              </div>
            {/if}
          </article>
        {/each}
      {/if}
    </div>
    <a
      href="/app/config-fetch"
      class="flex items-center justify-between gap-2 border-t border-border/80 bg-muted/10 px-4 py-3 text-xs font-medium text-muted-foreground outline-none transition-colors hover:bg-primary/5 hover:text-primary focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
      >{text("netfactGoCollect")}<ArrowUpRightIcon
        class="size-3.5"
        aria-hidden="true"
      /></a
    >
  </Card.Root>
</aside>
