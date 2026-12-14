<script lang="ts">
  import { onDestroy } from "svelte";
  import DashboardTabPanel from "$components/layout/DashboardTabPanel.svelte";
  import * as Tabs from "$lib/components/ui/tabs/index.js";
  import * as Card from "$lib/components/ui/card/index.js";
  import { Button } from "$lib/components/ui/button/index.js";
  import { Input } from "$lib/components/ui/input/index.js";
  import { Label } from "$lib/components/ui/label/index.js";
  import { Textarea } from "$lib/components/ui/textarea/index.js";
  import { Spinner } from "$lib/components/ui/spinner/index.js";
  import PlusIcon from "@lucide/svelte/icons/plus";
  import BracesIcon from "@lucide/svelte/icons/braces";
  import SearchIcon from "@lucide/svelte/icons/search";
  import RefreshCwIcon from "@lucide/svelte/icons/refresh-cw";
  import DownloadIcon from "@lucide/svelte/icons/download";
  import CopyPlusIcon from "@lucide/svelte/icons/copy-plus";
  import LinkIcon from "@lucide/svelte/icons/link";
  import { currentLanguageState, tr } from "$lib/i18n.js";
  import { createNormalizersWorkspace } from "../../application/createNormalizersWorkspace.js";
  import {
    selectedNormalizer,
    normalizerBindings,
    filterNormalizers,
    normalizerKey,
    type NetfactNormalizer,
  } from "../../model/normalizers.js";
  import { exportNormalizer } from "../../infrastructure/normalizersRuntime.js";
  import NetfactNormalizerEditor from "./NetfactNormalizerEditor.svelte";

  let { active }: { active: boolean } = $props();
  const workspace = createNormalizersWorkspace();
  const { state: snapshotStore } = workspace;
  let selected = $derived(selectedNormalizer($snapshotStore));
  let bindings = $derived(
    selected ? normalizerBindings($snapshotStore.catalog, selected) : [],
  );
  let filtered = $derived(
    filterNormalizers($snapshotStore.catalog, $snapshotStore.query),
  );
  let busy = $derived(!!$snapshotStore.saving || $snapshotStore.loading);
  let text = $derived.by(() => {
    $currentLanguageState;
    return (key: string) => tr(key);
  });
  let returnFocusTarget = $state<HTMLElement | null>(null);
  $effect(() => {
    void workspace.setPageContext({ active });
  });
  onDestroy(workspace.destroy);
  function create(trigger: HTMLElement, definition?: NetfactNormalizer) {
    returnFocusTarget = trigger;
    workspace.openCreate(definition);
  }
</script>

<DashboardTabPanel {active}>
  <div class="grid min-w-0 gap-4" aria-labelledby="netfact-normalizers-title">
    <div class="flex flex-wrap items-start justify-between gap-3">
      <div class="max-w-2xl space-y-1.5">
        <h2
          id="netfact-normalizers-title"
          tabindex="-1"
          class="text-lg font-semibold tracking-tight"
        >
          {text("normalizersTitle")}
        </h2>
        <p class="text-xs leading-6 text-muted-foreground">
          {text("normalizersDescription")}
        </p>
      </div>
      <div class="flex gap-2">
        <Button
          variant="outline"
          size="sm"
          disabled={busy}
          onclick={workspace.refresh}
          ><RefreshCwIcon
            class={$snapshotStore.loading ? "animate-spin" : ""}
            aria-hidden="true"
          />{text("netfactRefresh")}</Button
        >
        <Button
          size="sm"
          disabled={busy}
          onclick={(e) => create(e.currentTarget)}
          ><PlusIcon aria-hidden="true" />{text("normalizerCreate")}</Button
        >
      </div>
    </div>
    {#if $snapshotStore.error}<p
        role="alert"
        class="rounded-lg border border-destructive/20 bg-card p-4 text-sm text-destructive"
      >
        {$snapshotStore.error}
      </p>{/if}
    {#if $snapshotStore.messageKey}<p
        role="status"
        class="rounded-lg border border-primary/20 bg-primary/5 p-4 text-xs leading-5"
      >
        {text($snapshotStore.messageKey)}
      </p>{/if}
    <div
      class="grid min-w-0 items-start gap-4 lg:grid-cols-[19rem_minmax(0,1fr)]"
    >
      <Card.Root class="min-w-0 gap-0 overflow-hidden py-0">
        <div class="relative border-b p-3">
          <SearchIcon
            class="pointer-events-none absolute top-6 left-6 size-4 text-muted-foreground"
            aria-hidden="true"
          /><Input
            class="pl-9 text-xs"
            aria-label={text("normalizerSearch")}
            placeholder={text("normalizerSearch")}
            value={$snapshotStore.query}
            oninput={(e) => workspace.setQuery(e.currentTarget.value)}
          />
        </div>
        {#if !$snapshotStore.loaded && $snapshotStore.loading}<div
            role="status"
            class="flex items-center gap-2 p-5 text-xs text-muted-foreground"
          >
            <Spinner />{text("normalizerLoading")}
          </div>
        {:else if filtered.length}<ul
            class="max-h-[42rem] divide-y overflow-y-auto"
            aria-label={text("normalizersTitle")}
          >
            {#each filtered as definition (normalizerKey(definition))}<li>
                <button
                  type="button"
                  aria-pressed={normalizerKey(definition) ===
                    $snapshotStore.selectedKey}
                  disabled={!!$snapshotStore.saving}
                  class={`grid w-full gap-2 p-4 text-left transition-colors hover:bg-muted/50 focus-visible:outline-2 focus-visible:outline-primary disabled:opacity-50 ${normalizerKey(definition) === $snapshotStore.selectedKey ? "bg-primary/5 shadow-[inset_3px_0_0_var(--primary)]" : ""}`}
                  onclick={() => workspace.select(definition)}
                >
                  <span class="flex items-start gap-2"
                    ><BracesIcon
                      class="mt-0.5 size-4 shrink-0 text-primary"
                      aria-hidden="true"
                    /><span
                      class="min-w-0 break-all font-mono text-xs font-medium"
                      >{definition.id}</span
                    ></span
                  >
                  <span
                    class="flex flex-wrap items-center gap-2 text-[10px] text-muted-foreground"
                    ><span class="rounded border px-1.5 py-0.5"
                      >{text(
                        definition.id.startsWith("builtin.")
                          ? "normalizerBuiltin"
                          : "normalizerCustom",
                      )}</span
                    ><span
                      >{text("normalizerVersion")} {definition.version}</span
                    ><span class="ml-auto"
                      >{normalizerBindings($snapshotStore.catalog, definition)
                        .length}
                      {text("normalizerBindingsCount")}</span
                    ></span
                  >
                </button>
              </li>{/each}
          </ul>{:else}<p class="p-5 text-xs leading-6 text-muted-foreground">
            {text("normalizerNoMatches")}
          </p>{/if}
      </Card.Root>
      {#if selected}
        <Card.Root class="min-w-0 gap-0 overflow-hidden py-0">
          <div
            class="flex flex-wrap items-start justify-between gap-3 border-b p-5"
          >
            <div class="min-w-0 space-y-2">
              <h3 class="break-all font-mono text-sm font-semibold">
                {selected.id}<span class="text-muted-foreground"
                  >@{selected.version}</span
                >
              </h3>
              <span
                class="inline-flex rounded-md border bg-muted/25 px-2 py-1 text-[10px] text-muted-foreground"
                >{text(
                  selected.complete
                    ? "normalizerComplete"
                    : "normalizerPartial",
                )}</span
              >
              {#if selected.dataset_id}<p class="text-xs text-muted-foreground">
                  {text("netfactDataset")}: <code>{selected.dataset_id}</code>
                </p>{/if}
            </div>
            <div class="flex gap-2">
              <Button
                size="sm"
                variant="outline"
                disabled={busy}
                onclick={() => {
                  if (selected) exportNormalizer(selected);
                }}
                ><DownloadIcon aria-hidden="true" />{text(
                  "normalizerExport",
                )}</Button
              ><Button
                size="sm"
                variant="outline"
                disabled={busy}
                onclick={(e) => {
                  if (selected) create(e.currentTarget, selected);
                }}
                ><CopyPlusIcon aria-hidden="true" />{text(
                  "normalizerDerive",
                )}</Button
              >
            </div>
          </div>
          <div class="grid min-w-0 gap-5 p-5">
            <p class="text-xs leading-5 text-muted-foreground">
              {text("normalizerReadOnlyHint")}
            </p>
            <Tabs.Root value="rhai" class="min-w-0"
              ><Tabs.List aria-label={text("normalizerSource")}
                ><Tabs.Trigger value="rhai"
                  >{text("normalizerScript")}</Tabs.Trigger
                ><Tabs.Trigger value="textfsm"
                  >{text("normalizerTemplate")}</Tabs.Trigger
                ></Tabs.List
              >
              <Tabs.Content value="rhai"
                ><Textarea
                  readonly
                  spellcheck={false}
                  aria-label={text("normalizerScript")}
                  class="h-80 [field-sizing:fixed] whitespace-pre font-mono text-xs leading-5"
                  value={selected.script}
                /></Tabs.Content
              >
              <Tabs.Content value="textfsm"
                >{#if selected.textfsm !== null}<Textarea
                    readonly
                    spellcheck={false}
                    aria-label={text("normalizerTemplate")}
                    class="h-80 [field-sizing:fixed] whitespace-pre font-mono text-xs leading-5"
                    value={selected.textfsm}
                  />{:else}<p
                    class="rounded-lg border bg-muted/10 p-6 text-xs leading-6 text-muted-foreground"
                  >
                    {text("normalizerNativeJson")}
                  </p>{/if}</Tabs.Content
              >
            </Tabs.Root>
            <section
              class="grid gap-3 border-t pt-5"
              aria-labelledby="normalizer-bindings-title"
            >
              <h4
                id="normalizer-bindings-title"
                class="flex items-center gap-2 text-xs font-semibold"
              >
                <LinkIcon
                  class="size-4 text-primary"
                  aria-hidden="true"
                />{text("normalizerBindings")}
              </h4>
              {#if bindings.length}<ul class="grid gap-2">
                  {#each bindings as binding (JSON.stringify( [binding.profile, binding.format] ))}<li
                      class="flex flex-wrap items-center gap-2 rounded-md border bg-muted/15 px-3 py-2 font-mono text-xs"
                    >
                      <span>{binding.profile}</span><span
                        aria-hidden="true"
                        class="text-muted-foreground">→</span
                      ><span class="break-all text-muted-foreground"
                        >{binding.format}</span
                      >
                    </li>{/each}
                </ul>{:else}<p class="text-xs text-muted-foreground">
                  {text("normalizerUnbound")}
                </p>{/if}
              <form
                class="grid items-end gap-3 sm:grid-cols-[minmax(0,1fr)_minmax(0,1fr)_auto]"
                onsubmit={(event) => {
                  event.preventDefault();
                  void workspace.bind();
                }}
              >
                <div class="grid gap-2">
                  <Label for="normalizer-profile" class="text-xs"
                    >{text("normalizerProfile")}</Label
                  ><Input
                    id="normalizer-profile"
                    required
                    disabled={busy}
                    value={$snapshotStore.profile}
                    oninput={(e) =>
                      workspace.setBinding({ profile: e.currentTarget.value })}
                  />
                </div>
                <div class="grid gap-2">
                  <Label for="normalizer-format" class="text-xs"
                    >{text("normalizerFormat")}</Label
                  ><Input
                    id="normalizer-format"
                    required
                    disabled={busy}
                    value={$snapshotStore.format}
                    oninput={(e) =>
                      workspace.setBinding({ format: e.currentTarget.value })}
                  />
                </div>
                <Button type="submit" variant="outline" disabled={busy}
                  >{#if $snapshotStore.saving === "bind"}<Spinner
                    />{:else}<LinkIcon aria-hidden="true" />{/if}{text(
                    "normalizerBind",
                  )}</Button
                >
              </form>
              <p class="text-xs leading-5 text-muted-foreground">
                {text("normalizerBindingHint")}
              </p>
            </section>
          </div>
        </Card.Root>
      {/if}
    </div>
  </div>
</DashboardTabPanel>
<NetfactNormalizerEditor
  state={$snapshotStore}
  onChange={workspace.updateDraft}
  onSave={workspace.register}
  onClose={workspace.close}
  onImport={workspace.importPackage}
  onReturnFocus={() => {
    if (
      returnFocusTarget?.isConnected &&
      !returnFocusTarget.hasAttribute("disabled")
    )
      returnFocusTarget.focus();
    else document.getElementById("netfact-normalizers-title")?.focus();
  }}
/>
