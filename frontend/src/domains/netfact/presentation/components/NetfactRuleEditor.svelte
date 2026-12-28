<script lang="ts">
  import { TimerSelect } from "$domains/timers/index.js";
  import WorkflowIcon from "@lucide/svelte/icons/workflow";
  import XIcon from "@lucide/svelte/icons/x";
  import ScanSearchIcon from "@lucide/svelte/icons/scan-search";
  import SaveIcon from "@lucide/svelte/icons/save";
  import InfoIcon from "@lucide/svelte/icons/info";
  import * as Sheet from "$lib/components/ui/sheet/index.js";
  import { Button } from "$lib/components/ui/button/index.js";
  import { Input } from "$lib/components/ui/input/index.js";
  import { Label } from "$lib/components/ui/label/index.js";
  import { Spinner } from "$lib/components/ui/spinner/index.js";
  import MultiSelectField from "$components/fragments/MultiSelectField.svelte";
  import { currentLanguageState, tr } from "$lib/i18n.js";
  import type { NetfactRuleDraft, NetfactState } from "../../model/types.js";
  import { normalizerOptions } from "../../model/normalizerOptions.js";
  import NetfactNormalizerSelect from "./NetfactNormalizerSelect.svelte";

  let {
    state,
    onChange,
    onSave,
    onPreview,
    onOpenChange,
    onReturnFocus,
  }: {
    state: NetfactState;
    onChange: (patch: Partial<NetfactRuleDraft>) => void;
    onSave: () => Promise<void>;
    onPreview: () => Promise<void>;
    onOpenChange: (open: boolean) => void;
    onReturnFocus: () => void;
  } = $props();
  let text = $derived.by(() => {
    $currentLanguageState;
    return (key: string) => tr(key);
  });
  let busy = $derived(state.saving || state.loading);
  let options = $derived(normalizerOptions(state.normalizers, null, "running"));
  let hasNormalizer = $derived(
    options.some((option) => option.format === state.ruleDraft.format),
  );
  let groups = $derived(
    [
      ...new Set([
        ...state.selectorOptions.groups,
        ...state.connections.flatMap((connection) => connection.groups ?? []),
        ...state.ruleDraft.groups,
      ]),
    ]
      .sort()
      .map((value) => ({ value, label: value })),
  );
  let labels = $derived(
    [
      ...new Set([
        ...state.selectorOptions.labels,
        ...state.connections.flatMap((connection) => connection.labels ?? []),
        ...state.ruleDraft.labels,
      ]),
    ]
      .sort()
      .map((value) => ({ value, label: value })),
  );
  async function submit(event: SubmitEvent) {
    event.preventDefault();
    await onSave();
  }
</script>

<Sheet.Root open={state.ruleEditorOpen} {onOpenChange}>
  <Sheet.Content
    class="!w-full gap-0 p-0 sm:!max-w-[36rem]"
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
          state.editingRule ? "netfact-rule-vendor" : "netfact-rule-id",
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
          ><WorkflowIcon class="size-5" aria-hidden="true" /></span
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
          state.editingRule ? "netfactEditRule" : "netfactAddRule",
        )}</Sheet.Title
      >
      <Sheet.Description class="mt-1.5 text-xs leading-6"
        >{text("netfactRuleEditorDescription")}</Sheet.Description
      >
    </Sheet.Header>
    <form
      id="netfact-rule-form"
      class="min-h-0 flex-1 overflow-y-auto p-5 sm:p-6"
      onsubmit={submit}
    >
      <fieldset disabled={busy} class="grid min-w-0 gap-5">
        <div class="grid gap-2">
          <Label>{text("timerSelect")}</Label>
          <TimerSelect
            timers={state.timers}
            value={state.ruleDraft.timerId}
            disabled={busy}
            onChange={(timerId) => onChange({ timerId })}
          />
          <p class="text-xs leading-5 text-muted-foreground">
            {text("timerBindingHelp")}
          </p>
        </div>
        <div class="grid gap-2">
          <Label for="netfact-rule-id" class="text-xs"
            >{text("netfactRuleId")}</Label
          ><Input
            id="netfact-rule-id"
            class="h-10 text-xs"
            required
            maxlength={256}
            disabled={state.editingRule}
            placeholder="east-cisco"
            value={state.ruleDraft.id}
            oninput={(event) => onChange({ id: event.currentTarget.value })}
          />
        </div>
        <section
          class="grid gap-4 rounded-xl border bg-muted/10 p-4"
          aria-labelledby="netfact-rule-selector-title"
        >
          <div class="space-y-1">
            <h3 id="netfact-rule-selector-title" class="text-xs font-semibold">
              {text("netfactRuleConditions")}
            </h3>
            <p class="text-[11px] leading-5 text-muted-foreground">
              {text("netfactRuleLogic")}
            </p>
          </div>
          <div class="grid min-w-0 gap-4 sm:grid-cols-2">
            <MultiSelectField
              disabled={busy}
              maxSelected={128}
              labelText={text("netfactRuleGroups")}
              placeholderText={text("netfactRuleAnyGroup")}
              value={state.ruleDraft.groups}
              optionRows={groups}
              onValueChange={(groups) => onChange({ groups })}
            />
            <MultiSelectField
              disabled={busy}
              maxSelected={128}
              labelText={text("netfactRuleLabels")}
              placeholderText={text("netfactRuleAnyLabel")}
              value={state.ruleDraft.labels}
              optionRows={labels}
              onValueChange={(labels) => onChange({ labels })}
            />
          </div>
          <div class="grid gap-2">
            <Label for="netfact-rule-vendor" class="text-xs"
              >{text("netfactVendorRegex")}</Label
            ><Input
              id="netfact-rule-vendor"
              class="h-10 font-mono text-xs"
              maxlength={512}
              placeholder="(?i)^cisco$"
              value={state.ruleDraft.vendorRegex}
              oninput={(event) =>
                onChange({ vendorRegex: event.currentTarget.value })}
            />
            <p class="text-[11px] leading-5 text-muted-foreground">
              {text("netfactRuleVendorHint")}
            </p>
          </div>
          <div class="grid min-w-0 gap-4 sm:grid-cols-2">
            <div class="grid gap-2">
              <Label for="netfact-rule-model" class="text-xs"
                >{text("netfactModelRegex")}</Label
              ><Input
                id="netfact-rule-model"
                class="h-10 font-mono text-xs"
                maxlength={512}
                placeholder="^C9[23]00"
                value={state.ruleDraft.modelRegex}
                oninput={(event) =>
                  onChange({ modelRegex: event.currentTarget.value })}
              />
            </div>
            <div class="grid gap-2">
              <Label for="netfact-rule-version" class="text-xs"
                >{text("netfactVersionRegex")}</Label
              ><Input
                id="netfact-rule-version"
                class="h-10 font-mono text-xs"
                maxlength={512}
                placeholder={String.raw`^17\.9\.`}
                value={state.ruleDraft.versionRegex}
                oninput={(event) =>
                  onChange({ versionRegex: event.currentTarget.value })}
              />
            </div>
          </div>
          <p class="text-[11px] leading-5 text-muted-foreground">
            {text("netfactRuleRegexHint")}
          </p>
        </section>
        <NetfactNormalizerSelect
          id="netfact-rule-format"
          value={state.ruleDraft.format}
          {options}
          disabled={busy}
          onChange={(format) => onChange({ format })}
        />
        <p class="text-[11px] leading-5 text-muted-foreground">
          {text("netfactRuleNormalizerHint")}
        </p>

        <div
          class="flex items-start gap-2 rounded-lg bg-primary/[0.04] p-3 text-[11px] leading-5 text-muted-foreground"
        >
          <InfoIcon
            class="mt-0.5 size-3.5 shrink-0 text-primary"
            aria-hidden="true"
          />{text("netfactRuleIdentityHint")}
        </div>
        <section
          class="grid gap-3 rounded-xl border p-4"
          aria-labelledby="netfact-rule-preview-title"
        >
          <div class="flex items-center justify-between gap-2">
            <h3 id="netfact-rule-preview-title" class="text-xs font-semibold">
              {text("netfactRulePreviewTitle")}
            </h3>
            <Button
              type="button"
              size="sm"
              variant="outline"
              class="text-xs"
              disabled={busy || state.previewing || !hasNormalizer}
              onclick={onPreview}
              >{#if state.previewing}<Spinner
                  data-icon="inline-start"
                />{:else}<ScanSearchIcon aria-hidden="true" />{/if}{text(
                "netfactRulePreview",
              )}</Button
            >
          </div>
          {#if state.previewError}<p
              role="alert"
              class="break-words text-xs leading-5 text-destructive"
            >
              {state.previewError}
            </p>{/if}
          {#if state.rulePreview}
            <div
              role="status"
              class="flex flex-wrap gap-x-4 gap-y-1 text-[11px] text-muted-foreground"
            >
              <span
                >{text("netfactRuleMatched")}
                <strong class="text-foreground"
                  >{state.rulePreview.matched_count}</strong
                ></span
              ><span
                >{text("netfactRuleEffective")}
                <strong class="text-primary"
                  >{state.rulePreview.effective_count}</strong
                ></span
              ><span
                >{text("netfactRuleConflicts")}
                <strong
                  class={state.rulePreview.conflict_count
                    ? "text-destructive"
                    : "text-foreground"}
                  >{state.rulePreview.conflict_count}</strong
                ></span
              >
            </div>
            {#if state.rulePreview.conflict_count}<p
                class="text-[11px] leading-5 text-destructive"
              >
                {text("netfactRuleConflictHint")}
              </p>{/if}
            {#if state.rulePreview.devices.length}<ul
                class="max-h-64 divide-y overflow-y-auto rounded-md border"
                aria-label={text("netfactRulePreviewTitle")}
              >
                {#each state.rulePreview.devices as device (device.connection_name)}<li
                    class="grid gap-1 px-3 py-2 text-[11px]"
                  >
                    <div
                      class="flex flex-wrap items-center justify-between gap-1"
                    >
                      <span class="break-all font-medium"
                        >{device.connection_name}</span
                      ><span
                        class={device.conflicts.length
                          ? "text-destructive"
                          : "text-muted-foreground"}
                        >{text(
                          device.overridden
                            ? "netfactRuleOverridden"
                            : device.conflicts.length
                              ? "netfactRuleConflict"
                              : "netfactRuleInherited",
                        )}</span
                      >
                    </div>
                    <span
                      class="break-words font-mono text-[10px] text-muted-foreground"
                      >{[
                        device.vendor,
                        device.device_model,
                        device.serial_number,
                        device.software_version,
                      ]
                        .filter(Boolean)
                        .join(" · ") ||
                        device.profile ||
                        "—"}</span
                    >{#if device.conflicts.length}<span
                        class="break-all text-destructive"
                        >{device.conflicts.join(", ")}</span
                      >{/if}
                  </li>{/each}
              </ul>{/if}
            <p class="text-[11px] leading-5 text-muted-foreground">
              {text("netfactRulePreviewHint")}
            </p>
          {:else if !state.previewError}<p
              class="text-[11px] leading-5 text-muted-foreground"
            >
              {text("netfactRulePreviewEmpty")}
            </p>{/if}
        </section>
        {#if state.error}<p
            role="alert"
            class="break-words rounded-lg border border-destructive/15 bg-destructive/5 p-3 text-xs leading-5 text-destructive"
          >
            {state.error}
          </p>{/if}
      </fieldset>
    </form>
    <Sheet.Footer
      class="flex-row items-center justify-end gap-2 border-t bg-muted/10 p-4 sm:px-6"
      ><Button
        type="button"
        variant="outline"
        disabled={state.saving}
        onclick={() => onOpenChange(false)}>{text("netfactCancel")}</Button
      ><Button
        type="submit"
        form="netfact-rule-form"
        disabled={busy ||
          !hasNormalizer ||
          state.previewing ||
          !!state.rulePreview?.conflict_count}
        >{#if state.saving}<Spinner data-icon="inline-start" />{:else}<SaveIcon
            aria-hidden="true"
          />{/if}{text(
          state.saving ? "netfactSaving" : "netfactRuleSave",
        )}</Button
      ></Sheet.Footer
    >
  </Sheet.Content>
</Sheet.Root>
