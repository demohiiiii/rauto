<script lang="ts">
  import { onDestroy } from "svelte";
  import DashboardTabPanel from "$components/layout/DashboardTabPanel.svelte";
  import * as Dialog from "$lib/components/ui/dialog/index.js";
  import { Button } from "$lib/components/ui/button/index.js";
  import { Input } from "$lib/components/ui/input/index.js";
  import { Label } from "$lib/components/ui/label/index.js";
  import { Switch } from "$lib/components/ui/switch/index.js";
  import ClockIcon from "@lucide/svelte/icons/clock";
  import PlusIcon from "@lucide/svelte/icons/plus";
  import RefreshCwIcon from "@lucide/svelte/icons/refresh-cw";
  import PencilIcon from "@lucide/svelte/icons/pencil";
  import PauseIcon from "@lucide/svelte/icons/pause";
  import PlayIcon from "@lucide/svelte/icons/play";
  import Trash2Icon from "@lucide/svelte/icons/trash-2";
  import { currentLanguageState, tr } from "$lib/i18n.js";
  import { createTimersWorkspace } from "../../application/createTimersWorkspace.js";
  let { active }: { active: boolean } = $props();
  const workspace = createTimersWorkspace();
  const { state } = workspace;
  let busy = $derived($state.loading || $state.saving);
  let text = $derived.by(() => {
    $currentLanguageState;
    return (key: string) => tr(key);
  });
  $effect(() => {
    void workspace.setPageContext({ active });
  });
  onDestroy(workspace.destroy);
</script>

<DashboardTabPanel {active}>
  <div class="grid gap-5" aria-labelledby="timers-title">
    <div class="flex flex-wrap items-start justify-between gap-4">
      <div class="max-w-2xl space-y-1.5">
        <h2 id="timers-title" class="text-lg font-semibold tracking-tight">
          {text("timersTitle")}
        </h2>
        <p class="text-xs leading-6 text-muted-foreground">
          {text("timersDescription")}
        </p>
      </div>
      <div class="flex gap-2">
        <Button
          variant="outline"
          size="sm"
          disabled={busy}
          onclick={workspace.refresh}
          ><RefreshCwIcon
            class={$state.loading ? "animate-spin" : ""}
            aria-hidden="true"
          />{text("netfactRefresh")}</Button
        >
        <Button size="sm" disabled={busy} onclick={() => workspace.edit()}
          ><PlusIcon aria-hidden="true" />{text("timerCreate")}</Button
        >
      </div>
    </div>
    {#if $state.error && !$state.editorOpen}<p
        role="alert"
        class="rounded-lg border border-destructive/30 bg-destructive/5 p-3 text-sm text-destructive"
      >
        {$state.error}
      </p>{/if}
    <div
      class="rounded-xl border bg-muted/10 p-4 text-xs leading-6 text-muted-foreground"
    >
      {text("timerLifecycleHelp")}
    </div>
    {#if !$state.timers.length && !$state.loading}
      <div
        class="grid place-items-center gap-3 rounded-xl border border-dashed py-16 text-center"
      >
        <ClockIcon class="size-9 text-muted-foreground/50" aria-hidden="true" />
        <p class="text-sm font-medium">{text("timerEmpty")}</p>
        <p class="max-w-md px-4 text-xs leading-6 text-muted-foreground">
          {text("timerEmptyHint")}
        </p>
      </div>
    {:else}
      <div class="grid gap-3 md:grid-cols-2 xl:grid-cols-3">
        {#each $state.timers as timer (timer.id)}
          <article class="grid gap-4 rounded-xl border bg-card p-5 shadow-sm">
            <div class="flex items-start justify-between gap-3">
              <div class="flex min-w-0 items-center gap-3">
                <span
                  class="flex size-10 shrink-0 items-center justify-center rounded-xl bg-primary/8 text-primary"
                  ><ClockIcon class="size-5" aria-hidden="true" /></span
                >
                <div class="min-w-0">
                  <h3 class="truncate text-sm font-semibold">{timer.name}</h3>
                  <p class="mt-1 text-xs text-muted-foreground">
                    {timer.timezone}
                  </p>
                </div>
              </div>
              <span
                class={timer.enabled
                  ? "rounded-full bg-emerald-500/10 px-2 py-1 text-[10px] text-emerald-600"
                  : "rounded-full bg-muted px-2 py-1 text-[10px] text-muted-foreground"}
                >{text(timer.enabled ? "enabled" : "disabled")}</span
              >
            </div>
            <div class="rounded-lg border bg-muted/20 px-3 py-3">
              <p
                class="mb-1 text-[10px] uppercase tracking-wider text-muted-foreground"
              >
                {text("scheduleCron")}
              </p>
              <code class="text-base font-medium">{timer.cron_expression}</code>
            </div>
            <p class="break-all font-mono text-[10px] text-muted-foreground">
              {timer.id}
            </p>
            <div class="flex items-center justify-between gap-2 border-t pt-3">
              <span class="text-xs text-muted-foreground"
                >{text("timerReferences")}:
                <strong class="text-foreground">{timer.reference_count}</strong
                ></span
              >
              <div class="flex gap-1">
                <Button
                  variant="ghost"
                  size="icon-sm"
                  disabled={busy}
                  aria-label={text("timerEdit") + ": " + timer.name}
                  onclick={() => workspace.edit(timer)}
                  ><PencilIcon class="size-3.5" aria-hidden="true" /></Button
                >
                <Button
                  variant="ghost"
                  size="icon-sm"
                  disabled={busy}
                  aria-label={text(
                    timer.enabled ? "timerPause" : "timerResume",
                  ) +
                    ": " +
                    timer.name}
                  onclick={() => workspace.toggle(timer)}
                  >{#if timer.enabled}<PauseIcon
                      class="size-3.5"
                      aria-hidden="true"
                    />{:else}<PlayIcon
                      class="size-3.5"
                      aria-hidden="true"
                    />{/if}</Button
                >
                <Button
                  variant="ghost"
                  size="icon-sm"
                  disabled={busy || timer.reference_count > 0}
                  title={text(
                    timer.reference_count ? "timerDeleteBlocked" : "delete",
                  )}
                  aria-label={text("delete") + ": " + timer.name}
                  onclick={() => workspace.remove(timer)}
                  ><Trash2Icon class="size-3.5" aria-hidden="true" /></Button
                >
              </div>
            </div>
          </article>
        {/each}
      </div>
    {/if}
  </div>
</DashboardTabPanel>
<Dialog.Root
  open={$state.editorOpen}
  onOpenChange={(open) => {
    if (!open) workspace.close();
  }}
>
  <Dialog.Content
    class="sm:max-w-xl"
    onEscapeKeydown={(event) => {
      if ($state.saving) event.preventDefault();
    }}
    onInteractOutside={(event) => {
      if ($state.saving) event.preventDefault();
    }}
  >
    <Dialog.Header
      ><Dialog.Title
        >{text($state.editingId ? "timerEdit" : "timerCreate")}</Dialog.Title
      ><Dialog.Description>{text("timerEditorHelp")}</Dialog.Description
      ></Dialog.Header
    >
    <form
      class="grid gap-4"
      onsubmit={(event) => {
        event.preventDefault();
        void workspace.save();
      }}
    >
      <fieldset class="grid gap-4" disabled={$state.saving}>
        <div class="grid gap-2">
          <Label for="timer-name">{text("scheduleName")}</Label><Input
            id="timer-name"
            required
            maxlength={120}
            value={$state.draft.name}
            oninput={(e) => workspace.patch({ name: e.currentTarget.value })}
          />
        </div>
        <div class="grid gap-3 sm:grid-cols-2">
          <div class="grid gap-2">
            <Label for="timer-cron">{text("scheduleCron")}</Label><Input
              id="timer-cron"
              class="font-mono"
              required
              value={$state.draft.cron_expression}
              oninput={(e) =>
                workspace.patch({ cron_expression: e.currentTarget.value })}
            />
          </div>
          <div class="grid gap-2">
            <Label for="timer-timezone">{text("scheduleTimezone")}</Label><Input
              id="timer-timezone"
              required
              value={$state.draft.timezone}
              oninput={(e) =>
                workspace.patch({ timezone: e.currentTarget.value })}
            />
          </div>
        </div>
        <div class="flex items-center justify-between rounded-lg border p-3">
          <Label for="timer-enabled">{text("enabled")}</Label><Switch
            id="timer-enabled"
            checked={$state.draft.enabled}
            onCheckedChange={(enabled) => workspace.patch({ enabled })}
          />
        </div>
        <Button type="button" variant="outline" onclick={workspace.preview}
          >{text("scheduleNextFiveRuns")}</Button
        >
        {#if $state.nextRuns.length}<ol
            class="grid list-decimal gap-1 rounded-lg bg-muted/30 p-4 pl-8 font-mono text-xs"
          >
            {#each $state.nextRuns as run (run)}<li>{run}</li>{/each}
          </ol>{/if}
      </fieldset>
      {#if $state.error}<p role="alert" class="text-xs text-destructive">
          {$state.error}
        </p>{/if}
      <Dialog.Footer
        ><Button
          type="button"
          variant="outline"
          disabled={$state.saving}
          onclick={workspace.close}>{text("cancel")}</Button
        ><Button type="submit" disabled={$state.saving}
          >{text("timerSave")}</Button
        ></Dialog.Footer
      >
    </form>
  </Dialog.Content>
</Dialog.Root>
