<script lang="ts">
  import * as Select from "$lib/components/ui/select/index.js";
  import { Label } from "$lib/components/ui/label/index.js";
  import { currentLanguageState, tr } from "$lib/i18n.js";
  import {
    normalizerOptionLabel,
    type NormalizerOption,
  } from "../../model/normalizerOptions.js";

  let {
    id,
    value,
    options,
    disabled = false,
    onChange,
  }: {
    id: string;
    value: string;
    options: NormalizerOption[];
    disabled?: boolean;
    onChange: (format: string) => void;
  } = $props();
  let selected = $derived(options.find((option) => option.format === value));
  let text = $derived.by(() => {
    $currentLanguageState;
    return (key: string) => tr(key);
  });
</script>

<div class="grid min-w-0 gap-2">
  <Label for={id} class="text-xs">{text("netfactNormalizer")}</Label>
  <Select.Root type="single" {value} {disabled} onValueChange={onChange}>
    <Select.Trigger
      {id}
      class="h-auto min-h-10 w-full min-w-0 text-left"
      aria-label={text("netfactNormalizer")}
      aria-describedby={`${id}-hint`}
    >
      <span class="min-w-0 flex-1 space-y-0.5">
        {#if selected}
          <span class="block truncate text-xs"
            >{normalizerOptionLabel(selected)}</span
          >
          <span
            class="block truncate font-mono text-[10px] text-muted-foreground"
            >{selected.format}</span
          >
        {:else}
          <span class="block truncate text-xs"
            >{value || text("netfactSelectNormalizer")}</span
          >
        {/if}
      </span>
    </Select.Trigger>
    <Select.Content class="max-w-[min(32rem,calc(100vw-2rem))]">
      {#each options as option (option.format)}
        <Select.Item
          value={option.format}
          label={`${normalizerOptionLabel(option)} ${option.format}`}
          class="[&>span:last-child]:min-w-0 [&>span:last-child]:shrink [&>span:last-child]:whitespace-normal"
        >
          <span class="grid min-w-0 gap-1 py-1">
            <span class="text-xs [overflow-wrap:anywhere]"
              >{normalizerOptionLabel(option)}</span
            >
            <span class="break-all font-mono text-[10px] text-muted-foreground"
              >{option.format}</span
            >
          </span>
        </Select.Item>
      {/each}
      {#if !options.length}<p class="px-3 py-2 text-xs text-muted-foreground">
          {text("netfactNoNormalizers")}
        </p>{/if}
    </Select.Content>
  </Select.Root>
  {#if value && !selected}<p
      role="alert"
      class="break-words text-[11px] leading-5 text-destructive"
    >
      {text("netfactNormalizerUnavailable")}
    </p>{/if}
  <p id={`${id}-hint`} class="text-[11px] leading-5 text-muted-foreground">
    {text("netfactNormalizerHint")}
    <a
      href="/app/normalizers"
      class="font-medium text-primary underline underline-offset-4"
      >{text("netfactManageNormalizers")}</a
    >
  </p>
</div>
