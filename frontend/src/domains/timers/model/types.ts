export interface TimerDefinition {
  name: string;
  cron_expression: string;
  timezone: string;
  enabled: boolean;
}
export interface StoredTimer extends TimerDefinition {
  id: string;
  reference_count: number;
  created_at: string;
  updated_at: string;
}
export interface TimerApi {
  list(): Promise<StoredTimer[]>;
  create(definition: TimerDefinition): Promise<StoredTimer>;
  update(id: string, definition: TimerDefinition): Promise<StoredTimer>;
  remove(id: string): Promise<{ id: string; changed: boolean }>;
  setEnabled(id: string, enabled: boolean): Promise<StoredTimer>;
  preview(
    definition: Pick<TimerDefinition, "cron_expression" | "timezone">,
  ): Promise<{ next_runs: string[] }>;
}
export interface TimersState {
  timers: StoredTimer[];
  draft: TimerDefinition;
  editingId: string;
  editorOpen: boolean;
  loading: boolean;
  saving: boolean;
  error: string;
  nextRuns: string[];
}
export function newTimerDraft(): TimerDefinition {
  return {
    name: "",
    cron_expression: "*/15 * * * *",
    timezone: "Asia/Shanghai",
    enabled: true,
  };
}
