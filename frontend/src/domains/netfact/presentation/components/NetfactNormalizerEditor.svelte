<script lang="ts">
  import * as Sheet from "$lib/components/ui/sheet/index.js";
  import { Button } from "$lib/components/ui/button/index.js";
  import { Input } from "$lib/components/ui/input/index.js";
  import { Label } from "$lib/components/ui/label/index.js";
  import { Textarea } from "$lib/components/ui/textarea/index.js";
  import { Checkbox } from "$lib/components/ui/checkbox/index.js";
  import { Spinner } from "$lib/components/ui/spinner/index.js";
  import UploadIcon from "@lucide/svelte/icons/upload";
  import SaveIcon from "@lucide/svelte/icons/save";
  import XIcon from "@lucide/svelte/icons/x";
  import { currentLanguageState, tr } from "$lib/i18n.js";
  import type {
    NormalizerDraft,
    NormalizersState,
  } from "../../model/normalizers.js";

  let {
    state: snapshot,
    onChange,
    onSave,
    onClose,
    onImport,
    onReturnFocus,
  }: {
    state: NormalizersState;
    onChange: (patch: Partial<NormalizerDraft>) => void;
    onSave: () => Promise<void>;
    onClose: () => void;
    onImport: (file: File) => Promise<void>;
    onReturnFocus: () => void;
  } = $props();
  let fileInput = $state<HTMLInputElement | null>(null);
  let busy = $derived(!!snapshot.saving || snapshot.loading);
  let text = $derived.by(() => {
    $currentLanguageState;
    return (key: string) => tr(key);
  });
</script>

<Sheet.Root
  open={snapshot.editorOpen}
  onOpenChange={(open) => {
    if (!open) onClose();
  }}
>
  <Sheet.Content
    class="!w-full gap-0 p-0 sm:!max-w-[56rem]"
    showCloseButton={false}
    onEscapeKeydown={(event) => {
      if (snapshot.saving) event.preventDefault();
    }}
    onInteractOutside={(event) => {
      if (snapshot.saving) event.preventDefault();
    }}
    onOpenAutoFocus={(event) => {
      event.preventDefault();
      document.getElementById("normalizer-id")?.focus();
    }}
    onCloseAutoFocus={(event) => {
      event.preventDefault();
      onReturnFocus();
    }}
  >
    <Sheet.Header class="border-b bg-muted/15 px-5 py-5 sm:px-6">
      <div class="flex items-start justify-between gap-3">
        <div class="space-y-1.5">
          <Sheet.Title>{text("normalizerCreate")}</Sheet.Title>
          <Sheet.Description class="text-xs leading-5"
            >{text("normalizerImmutableHint")}</Sheet.Description
          >
        </div>
        <Button
          variant="ghost"
          size="icon-sm"
          disabled={!!snapshot.saving}
          aria-label={text("netfactCloseEditor")}
          onclick={onClose}><XIcon aria-hidden="true" /></Button
        >
      </div>
    </Sheet.Header>
    <form
      id="normalizer-form"
      class="min-h-0 flex-1 overflow-y-auto p-5 sm:p-6"
      onsubmit={(event) => {
        event.preventDefault();
        void onSave();
      }}
    >
      <fieldset disabled={busy} class="grid min-w-0 gap-5">
        <div
          class="flex flex-wrap items-center justify-between gap-3 rounded-lg border bg-muted/10 p-3"
        >
          <p class="text-xs text-muted-foreground">
            {text("normalizerImportHint")}
          </p>
          <input
            bind:this={fileInput}
            type="file"
            accept=".json,application/json"
            class="hidden"
            aria-label={text("normalizerImport")}
            onchange={(event) => {
              const file = event.currentTarget.files?.[0];
              event.currentTarget.value = "";
              if (file) void onImport(file);
            }}
          />
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={snapshot.importing}
            onclick={() => fileInput?.click()}
          >
            {#if snapshot.importing}<Spinner />{:else}<UploadIcon
                aria-hidden="true"
              />{/if}{text("normalizerImport")}
          </Button>
        </div>
        <div class="grid gap-4 sm:grid-cols-[minmax(0,1fr)_10rem]">
          <div class="grid gap-2">
            <Label for="normalizer-id">{text("normalizerId")}</Label>
            <Input
              id="normalizer-id"
              required
              value={snapshot.draft.id}
              oninput={(e) => onChange({ id: e.currentTarget.value })}
            />
          </div>
          <div class="grid gap-2">
            <Label for="normalizer-version">{text("normalizerVersion")}</Label>
            <Input
              id="normalizer-version"
              required
              value={snapshot.draft.version}
              oninput={(e) => onChange({ version: e.currentTarget.value })}
            />
          </div>
        </div>
        <div class="grid gap-2">
          <Label for="normalizer-dataset">{text("normalizerDataset")}</Label>
          <Input
            id="normalizer-dataset"
            maxlength={64}
            value={snapshot.draft.datasetId}
            oninput={(event) =>
              onChange({ datasetId: event.currentTarget.value })}
          />
          <p class="text-xs leading-5 text-muted-foreground">
            {text("normalizerDatasetHint")}
          </p>
        </div>
        <div class="flex items-start gap-3 rounded-lg border p-3">
          <Checkbox
            id="normalizer-complete"
            checked={snapshot.draft.complete}
            onCheckedChange={(checked) => onChange({ complete: checked })}
          />
          <div class="grid gap-1">
            <Label for="normalizer-complete">{text("normalizerComplete")}</Label
            >
            <p class="text-xs leading-5 text-muted-foreground">
              {text("normalizerCompleteHint")}
            </p>
          </div>
        </div>
        <div class="grid gap-2">
          <Label for="normalizer-script">{text("normalizerScript")}</Label>
          <p class="text-xs leading-5 text-muted-foreground">
            {text("normalizerScriptHint")}
          </p>
          <Textarea
            id="normalizer-script"
            required
            spellcheck={false}
            autocapitalize="off"
            autocomplete="off"
            class="h-72 [field-sizing:fixed] whitespace-pre font-mono text-xs leading-5"
            value={snapshot.draft.script}
            oninput={(e) => onChange({ script: e.currentTarget.value })}
          />
        </div>
        <div class="grid gap-3">
          <div class="flex items-center gap-2">
            <Checkbox
              id="normalizer-use-textfsm"
              checked={snapshot.draft.useTextfsm}
              onCheckedChange={(checked) => onChange({ useTextfsm: checked })}
            /><Label for="normalizer-use-textfsm"
              >{text("normalizerUseTextfsm")}</Label
            >
          </div>
          <p class="text-xs leading-5 text-muted-foreground">
            {text("normalizerTextfsmHint")}
          </p>
          {#if snapshot.draft.useTextfsm}<Label
              for="normalizer-template"
              class="sr-only">{text("normalizerTemplate")}</Label
            ><Textarea
              id="normalizer-template"
              required
              spellcheck={false}
              autocapitalize="off"
              autocomplete="off"
              class="h-60 [field-sizing:fixed] whitespace-pre font-mono text-xs leading-5"
              value={snapshot.draft.textfsm}
              oninput={(e) => onChange({ textfsm: e.currentTarget.value })}
            />{/if}
        </div>
      </fieldset>
      {#if snapshot.editorError}<p
          role="alert"
          class="mt-4 break-words text-sm text-destructive"
        >
          {snapshot.editorError}
        </p>{/if}
    </form>
    <Sheet.Footer
      class="flex-row justify-end border-t bg-muted/10 px-5 py-4 sm:px-6"
    >
      <Button
        type="button"
        variant="outline"
        disabled={!!snapshot.saving}
        onclick={onClose}>{text("normalizerCancel")}</Button
      >
      <Button
        form="normalizer-form"
        type="submit"
        disabled={busy || snapshot.importing}
      >
        {#if snapshot.saving === "register"}<Spinner />{:else}<SaveIcon
            aria-hidden="true"
          />{/if}{text("normalizerRegister")}
      </Button>
    </Sheet.Footer>
  </Sheet.Content>
</Sheet.Root>
