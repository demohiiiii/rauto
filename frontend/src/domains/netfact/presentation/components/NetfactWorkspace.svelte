<script lang="ts">
  import { onDestroy } from "svelte";
  import CircleAlertIcon from "@lucide/svelte/icons/circle-alert";
  import CircleCheckIcon from "@lucide/svelte/icons/circle-check";
  import XIcon from "@lucide/svelte/icons/x";
  import { Button } from "$lib/components/ui/button/index.js";
  import DashboardTabPanel from "$components/layout/DashboardTabPanel.svelte";
  import { currentLanguageState, tr } from "$lib/i18n.js";
  import {
    createNetfactWorkspace,
    type NetfactBinding,
    type NetfactRule,
  } from "../../index.js";
  import { netfactOverview } from "../../model/overview.js";
  import NetfactDestination from "./NetfactDestination.svelte";
  import NetfactBindings from "./NetfactBindings.svelte";
  import NetfactDelivery from "./NetfactDelivery.svelte";
  import NetfactBindingEditor from "./NetfactBindingEditor.svelte";
  import NetfactRules from "./NetfactRules.svelte";
  import NetfactRuleEditor from "./NetfactRuleEditor.svelte";

  let { active }: { active: boolean } = $props();
  const workspace = createNetfactWorkspace();
  const { state: snapshotStore } = workspace;
  let overview = $derived(netfactOverview($snapshotStore));
  let text = $derived.by(() => {
    $currentLanguageState;
    return (key: string) => tr(key);
  });
  let returnFocusTarget = $state<HTMLElement | null>(null);
  let pendingReturnFocus = $state(false);

  $effect(() => {
    void workspace.setPageContext({ active });
  });
  onDestroy(workspace.destroy);
  $effect(() => {
    if (!pendingReturnFocus) return;
    if (active && ($snapshotStore.loading || $snapshotStore.saving)) return;
    pendingReturnFocus = false;
    if (!active) return;
    const target = returnFocusTarget?.isConnected
      ? returnFocusTarget
      : document.getElementById("netfact-bindings-title");
    target?.focus();
  });

  function create(trigger: HTMLButtonElement) {
    returnFocusTarget = trigger;
    workspace.openCreate();
  }
  function edit(binding: NetfactBinding, trigger: HTMLButtonElement) {
    returnFocusTarget = trigger;
    workspace.edit(binding);
  }
  function createRule(trigger: HTMLButtonElement) {
    returnFocusTarget = trigger;
    workspace.openCreateRule();
  }
  function editRule(rule: NetfactRule, trigger: HTMLButtonElement) {
    returnFocusTarget = trigger;
    workspace.editRule(rule);
  }
</script>

<DashboardTabPanel {active}>
  <div class="grid min-w-0 gap-4">
    <NetfactDestination
      state={$snapshotStore}
      {overview}
      onRefresh={workspace.refresh}
      onCreate={create}
    />
    {#if $snapshotStore.error && !$snapshotStore.editorOpen && !$snapshotStore.ruleEditorOpen}
      <div
        role="alert"
        class="flex items-start gap-3 rounded-lg border border-destructive/20 bg-card px-4 py-3 text-sm shadow-xs"
      >
        <CircleAlertIcon
          class="mt-0.5 size-4 shrink-0 text-destructive"
          aria-hidden="true"
        />
        <div class="min-w-0 flex-1 space-y-1">
          <p class="text-xs font-medium text-destructive">
            {text("netfactLoadFailed")}
          </p>
          <p class="break-words text-xs leading-5 text-muted-foreground">
            {$snapshotStore.error}
          </p>
        </div>
        <Button
          type="button"
          variant="ghost"
          size="sm"
          class="h-7 shrink-0 text-xs"
          disabled={$snapshotStore.loading || $snapshotStore.saving}
          onclick={workspace.refresh}>{text("netfactRetry")}</Button
        >
      </div>
    {/if}
    {#if $snapshotStore.messageKey}
      <div
        role="status"
        class="flex items-center gap-2 rounded-lg border border-primary/15 bg-card px-4 py-2.5 text-xs shadow-xs"
      >
        <CircleCheckIcon
          class="size-4 shrink-0 text-primary"
          aria-hidden="true"
        /><span class="min-w-0 flex-1 text-muted-foreground"
          >{text($snapshotStore.messageKey)}</span
        ><Button
          type="button"
          variant="ghost"
          size="icon-sm"
          class="size-6 shrink-0 text-muted-foreground"
          aria-label={text("netfactDismiss")}
          onclick={workspace.dismissMessage}
          ><XIcon class="size-3" aria-hidden="true" /></Button
        >
      </div>
    {/if}
    <div
      class="grid min-w-0 items-start gap-4 xl:grid-cols-[minmax(0,1fr)_18rem]"
    >
      <div class="grid min-w-0 gap-4">
        <NetfactRules
          state={$snapshotStore}
          onCreate={createRule}
          onEdit={editRule}
          onDisable={workspace.disableRule}
        />
        <NetfactBindings
          state={$snapshotStore}
          {overview}
          onQuery={workspace.setQuery}
          onFilter={workspace.setBindingFilter}
          onClear={workspace.clearFilters}
          onCreate={create}
          onEdit={edit}
          onDisable={workspace.disable}
          onCollect={workspace.collect}
        />
      </div>
      {#if $snapshotStore.loaded}<NetfactDelivery
          {overview}
          refreshedAt={$snapshotStore.refreshedAt}
          deliveries={$snapshotStore.deliveries}
          busy={$snapshotStore.loading || $snapshotStore.saving}
          onRetry={workspace.retryDelivery}
          onDiscard={workspace.discardDelivery}
        />{/if}
    </div>
  </div>
</DashboardTabPanel>
<NetfactBindingEditor
  state={$snapshotStore}
  onChange={workspace.updateDraft}
  onSave={workspace.save}
  onInherit={workspace.inherit}
  onOpenChange={workspace.setEditorOpen}
  onReturnFocus={() => {
    pendingReturnFocus = true;
  }}
/>
<NetfactRuleEditor
  state={$snapshotStore}
  onChange={workspace.updateRuleDraft}
  onSave={workspace.saveRule}
  onPreview={workspace.previewRule}
  onOpenChange={workspace.setRuleEditorOpen}
  onReturnFocus={() => {
    pendingReturnFocus = true;
  }}
/>
