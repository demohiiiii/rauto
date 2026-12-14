import {
  listTimers,
  createSchedule,
  deleteSchedule,
  listConfigCommands,
  listConnections,
  listInventoryGroups,
  listInventoryLabels,
  listScheduleRuns,
  listSchedules,
  listTemplateResource,
  previewSchedule,
  runScheduleNow,
  setScheduleEnabled,
  updateSchedule,
} from "../../../api/client.js";
import type { ScheduleApi } from "../model/types.js";

export const scheduleApi: ScheduleApi = {
  listTimers,
  createSchedule,
  deleteSchedule,
  listConfigCommands,
  listConnections,
  listInventoryGroups,
  listInventoryLabels,
  listScheduleRuns,
  listSchedules,
  listTemplateResource,
  previewSchedule,
  runScheduleNow,
  setScheduleEnabled,
  updateSchedule,
};
