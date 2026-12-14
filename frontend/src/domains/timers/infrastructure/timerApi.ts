import {
  listTimers,
  createTimer,
  updateTimer,
  deleteTimer,
  setTimerEnabled,
  previewSchedule,
} from "$api/client.js";
import type { TimerApi } from "../model/types.js";
export const timerApi: TimerApi = {
  list: listTimers,
  create: createTimer,
  update: updateTimer,
  remove: deleteTimer,
  setEnabled: setTimerEnabled,
  preview: previewSchedule,
};
