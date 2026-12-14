<script lang="ts">
  import { TimerSelect } from "$domains/timers/index.js";
  import PlusIcon from "@lucide/svelte/icons/plus";
  import XIcon from "@lucide/svelte/icons/x";
  import SaveIcon from "@lucide/svelte/icons/save";
  import ServerIcon from "@lucide/svelte/icons/server";
  import LayersIcon from "@lucide/svelte/icons/layers";
  import ChevronRightIcon from "@lucide/svelte/icons/chevron-right";
  import CircleAlertIcon from "@lucide/svelte/icons/circle-alert";
  import InfoIcon from "@lucide/svelte/icons/info";
  import * as Sheet from "$lib/components/ui/sheet/index.js";
  import * as Select from "$lib/components/ui/select/index.js";
  import { Button } from "$lib/components/ui/button/index.js";
  import { Input } from "$lib/components/ui/input/index.js";
  import { Label } from "$lib/components/ui/label/index.js";
  import { Spinner } from "$lib/components/ui/spinner/index.js";
  import { currentLanguageState, tr } from "$lib/i18n.js";
  import type { NetfactBindingDraft, NetfactState } from "../../model/types.js";
  import { normalizerOptions } from "../../model/normalizerOptions.js";
  import NetfactNormalizerSelect from "./NetfactNormalizerSelect.svelte";

  let {
    state,
    onChange,
    onSave,
    onInherit,
    onOpenChange,
    onReturnFocus,
  }: {
    state: NetfactState;
    onChange: (patch: Partial<NetfactBindingDraft>) => void;
    onSave: () => Promise<void>;
    onInherit: () => Promise<void>;
    onOpenChange: (open: boolean) => void;
    onReturnFocus: () => void;
  } = $props();
  let text = $derived.by(() => {
    $currentLanguageState;
    return (key: string) => tr(key);
  });
  let selectedConnection = $derived(
    state.connections.find(
      (connection) => connection.name === state.draft.connectionName,
    ),
  );
  let busy = $derived(state.saving || state.loading);
  let options = $derived(
    selectedConnection
      ? normalizerOptions(
          state.normalizers,
          selectedConnection.profile,
          state.draft.kind,
        )
      : [],
  );
  let hasNormalizer = $derived(
    options.some((option) => option.format === state.draft.format),
  );
  async function submit(event: SubmitEvent) {
    event.preventDefault();
    await onSave();
  }
</script>

<Sheet.Root open={state.editorOpen} {onOpenChange}>
  <Sheet.Content
    class="!w-full gap-0 p-0 sm:!max-w-[32rem]"
    showCloseButton={false}
    onEscapeKeydown={(event) => {
      if (state.saving) event.preventDefault();
    }}
    onInteractOutside={(event) => {
      if (state.saving) event.preventDefault();
    }}
    onOpenAutoFocus={(event) => {
      event.preventDefault();
      document
        .getElementById(
          state.editing ? "netfact-device-id" : "netfact-connection",
        )
        ?.focus();
    }}
    onCloseAutoFocus={(event) => {
      event.preventDefault();
      onReturnFocus();
    }}
  >
    <Sheet.Header class="gap-0 border-b bg-muted/15 p-5 text-left sm:p-6">
      <div class="mb-4 flex items-center justify-between">
        <span
          class="flex size-10 items-center justify-center rounded-xl border border-primary/15 bg-primary/5 text-primary"
          ><PlusIcon class="size-5" aria-hidden="true" /></span
        ><Button
          type="button"
          variant="ghost"
          size="icon-sm"
          disabled={state.saving}
          aria-label={text("netfactCloseEditor")}
          onclick={() => onOpenChange(false)}
          ><XIcon class="size-4" aria-hidden="true" /></Button
        >
      </div>
      <Sheet.Title class="text-lg font-semibold tracking-tight"
        >{text(
          state.editing ? "netfactEditBinding" : "netfactNewBinding",
        )}</Sheet.Title
      >
      <Sheet.Description class="mt-1.5 text-xs leading-6"
        >{text("netfactEditorDescription")}</Sheet.Description
      >
      <div
        class="mt-4 flex items-center gap-1.5 text-[11px] text-muted-foreground"
      >
        <LayersIcon class="size-3.5" aria-hidden="true" />{text(
          "netfactSpace",
        )}<span
          class="ml-1 rounded-md border bg-card px-2 py-0.5 font-medium text-foreground"
          >{state.sinks[0]?.space_id}</span
        >
      </div>
    </Sheet.Header>

    <form
      id="netfact-binding-form"
      class="min-h-0 flex-1 overflow-y-auto p-5 sm:p-6"
      onsubmit={submit}
    >
      <fieldset disabled={busy} class="grid min-w-0 gap-6">
        <div class="grid gap-2">
          <Label>{text("timerSelect")}</Label>
          <TimerSelect
            timers={state.timers}
            value={state.draft.timerId}
            disabled={busy}
            onChange={(timerId) => onChange({ timerId })}
          />
          <p class="text-xs leading-5 text-muted-foreground">
            {text("timerBindingHelp")}
          </p>
        </div>
        <section class="grid gap-4" aria-labelledby="netfact-source-fields">
          <div class="flex items-center gap-2">
            <span
              class="font-mono text-[10px] text-muted-foreground/60"
              aria-hidden="true">01</span
            >
            <h3 id="netfact-source-fields" class="text-xs font-semibold">
              {text("netfactSourceSection")}
            </h3>
            <span class="ml-1 h-px flex-1 bg-border/70" aria-hidden="true"
            ></span>
          </div>
          <div class="grid gap-2">
            <Label for="netfact-connection" class="text-xs"
              >{text("netfactConnection")}</Label
            ><Select.Root
              type="single"
              value={state.draft.connectionName}
              disabled={busy || state.editing}
              onValueChange={(connectionName) => onChange({ connectionName })}
              ><Select.Trigger
                id="netfact-connection"
                class="h-10 w-full"
                aria-label={text("netfactConnection")}
                ><span class="truncate"
                  >{state.draft.connectionName ||
                    text("netfactSelectConnection")}</span
                ></Select.Trigger
              ><Select.Content
                >{#each state.connections.filter((connection) => connection.enabled) as connection (connection.name)}<Select.Item
                    value={connection.name}>{connection.name}</Select.Item
                  >{/each}</Select.Content
              ></Select.Root
            >
          </div>
          {#if selectedConnection}<div
              class="flex items-center gap-2.5 rounded-lg border border-border/70 bg-muted/20 px-3 py-2.5 text-xs"
            >
              <ServerIcon
                class="size-3.5 shrink-0 text-primary"
                aria-hidden="true"
              /><span class="text-muted-foreground"
                >{text("netfactProfile")}</span
              ><span class="ml-auto truncate font-mono text-[11px]"
                >{selectedConnection.profile ||
                  text("netfactAutoProfile")}</span
              >
            </div>{/if}
          <div class="grid gap-2">
            <Label for="netfact-device-id" class="text-xs"
              >{text("netfactDeviceIdOptional")}</Label
            ><Input
              id="netfact-device-id"
              class="h-10 font-mono text-xs"
              maxlength={256}
              placeholder={selectedConnection?.name ||
                text("netfactDeviceIdPlaceholder")}
              value={state.draft.deviceId}
              oninput={(event) =>
                onChange({ deviceId: event.currentTarget.value })}
            />
            <p class="text-[11px] leading-5 text-muted-foreground">
              {text("netfactDeviceIdHint")}
            </p>
          </div>
        </section>

        <section class="grid gap-4" aria-labelledby="netfact-format-fields">
          <div class="flex items-center gap-2">
            <span
              class="font-mono text-[10px] text-muted-foreground/60"
              aria-hidden="true">02</span
            >
            <h3 id="netfact-format-fields" class="text-xs font-semibold">
              {text("netfactFormatSection")}
            </h3>
            <span class="ml-1 h-px flex-1 bg-border/70" aria-hidden="true"
            ></span>
          </div>
          <div class="grid gap-2">
            <Label for="netfact-kind" class="text-xs"
              >{text("netfactCollectionKind")}</Label
            >
            <Select.Root
              type="single"
              value={state.draft.kind}
              disabled={busy || state.editing || !selectedConnection}
              onValueChange={(kind) =>
                onChange({
                  kind,
                  format: "",
                })}
            >
              <Select.Trigger
                id="netfact-kind"
                class="h-10 w-full"
                aria-label={text("netfactCollectionKind")}
              >
                {state.draft.kind === "running"
                  ? text("netfactRunningConfig")
                  : state.draft.kind}
              </Select.Trigger>
              <Select.Content>
                <Select.Item value="running"
                  >{text("netfactRunningConfig")}</Select.Item
                >
                {#each [...new Set( [...(selectedConnection?.collectionKinds ?? []), state.draft.kind] )].filter((kind) => kind !== "running") as kind (kind)}
                  <Select.Item value={kind}>{kind}</Select.Item>
                {/each}
              </Select.Content>
            </Select.Root>
            <p class="text-[11px] leading-5 text-muted-foreground">
              {text("netfactCollectionKindHint")}
            </p>
          </div>
          {#if state.draft.kind !== "running"}
            <div class="grid gap-2">
              <Label for="netfact-dataset" class="text-xs"
                >{text("netfactDataset")}</Label
              >
              <Input
                id="netfact-dataset"
                readonly
                value={options.find(
                  (option) => option.format === state.draft.format,
                )?.dataset_id ?? ""}
              />
              <p class="text-[11px] leading-5 text-muted-foreground">
                {text("netfactDatasetHint")}
              </p>
            </div>
          {/if}
          <NetfactNormalizerSelect
            id="netfact-format"
            value={state.draft.format}
            {options}
            disabled={busy || !selectedConnection}
            onChange={(format) => onChange({ format })}
          />
          {#if selectedConnection && (!selectedConnection.profile || selectedConnection.profile === "autodetect")}
            <p class="text-[11px] leading-5 text-muted-foreground">
              {text("netfactRuleNormalizerHint")}
            </p>
          {/if}
        </section>

        <details
          class="group border-t pt-4"
          open={state.editing &&
            state.draft.connectionId !== state.draft.connectionName}
        >
          <summary
            class="flex cursor-pointer list-none items-center gap-2 rounded-md text-xs font-medium outline-none focus-visible:ring-2 focus-visible:ring-ring"
            ><ChevronRightIcon
              class="size-3.5 text-muted-foreground transition-transform group-open:rotate-90 motion-reduce:transition-none"
              aria-hidden="true"
            />{text("netfactAdvanced")}</summary
          >
          <div class="mt-4 grid gap-2">
            <Label for="netfact-connection-id" class="text-xs"
              >{text("netfactConnectionId")}</Label
            ><Input
              id="netfact-connection-id"
              class="h-10 font-mono text-xs"
              maxlength={256}
              placeholder={state.draft.connectionName}
              value={state.draft.connectionId}
              oninput={(event) =>
                onChange({ connectionId: event.currentTarget.value })}
            />
            <p class="text-[11px] leading-5 text-muted-foreground">
              {text("netfactConnectionIdHint")}
            </p>
          </div>
        </details>

        <div
          class="flex items-start gap-2 rounded-lg bg-primary/[0.04] p-3 text-[11px] leading-5 text-muted-foreground"
        >
          <InfoIcon
            class="mt-0.5 size-3.5 shrink-0 text-primary"
            aria-hidden="true"
          />{text("netfactCaptureHint")}
        </div>
        {#if state.editing}
          <div class="grid gap-2 border-t pt-4">
            <p class="text-[11px] leading-5 text-muted-foreground">
              {text("netfactInheritHint")}
            </p>
            <Button
              type="button"
              variant="outline"
              size="sm"
              class="w-fit text-xs"
              disabled={busy}
              onclick={onInherit}>{text("netfactInherit")}</Button
            >
          </div>
        {/if}
        {#if selectedConnection && !selectedConnection.enabled}<p
            role="alert"
            class="text-xs text-destructive"
          >
            {text("netfactConnectionDisabled")}
          </p>{/if}
        {#if state.error}<div
            role="alert"
            class="flex items-start gap-2 rounded-lg border border-destructive/15 bg-destructive/5 p-3 text-xs leading-5 text-destructive"
          >
            <CircleAlertIcon
              class="mt-0.5 size-3.5 shrink-0"
              aria-hidden="true"
            /><span>{state.error}</span>
          </div>{/if}
      </fieldset>
    </form>
    <Sheet.Footer
      class="flex-row items-center justify-end gap-2 border-t bg-muted/10 p-4 sm:px-6"
    >
      <Button
        type="button"
        variant="outline"
        disabled={state.saving}
        onclick={() => onOpenChange(false)}>{text("netfactCancel")}</Button
      >
      <Button
        type="submit"
        form="netfact-binding-form"
        disabled={busy || !selectedConnection?.enabled || !hasNormalizer}
        >{#if state.saving}<Spinner data-icon="inline-start" />{:else}<SaveIcon
            data-icon="inline-start"
            aria-hidden="true"
          />{/if}{text(state.saving ? "netfactSaving" : "netfactSave")}</Button
      >
    </Sheet.Footer>
  </Sheet.Content>
</Sheet.Root>
