import {
  listTimers,
  listConnections,
  listShowObjects,
  collectNetfactBinding,
  listNetfactBindings,
  listNetfactSinks,
  listNetfactStatus,
  listNetfactDeliveries,
  retryNetfactDelivery,
  discardNetfactDelivery,
  upsertNetfactBinding,
  disableNetfactBinding,
  listNetfactRules,
  upsertNetfactRule,
  disableNetfactRule,
  previewNetfactRule,
  inheritNetfactBinding,
  listInventoryGroups,
  listInventoryLabels,
  listNetfactNormalizers,
} from "../../../api/client.js";
import type { NetfactApi } from "../model/types.js";

export const netfactApi: NetfactApi = {
  listTimers,
  collect: collectNetfactBinding,
  listNormalizers: listNetfactNormalizers,
  listSinks: listNetfactSinks,
  listBindings: listNetfactBindings,
  listStatus: listNetfactStatus,
  listDeliveries(sinkId) {
    return listNetfactDeliveries(sinkId);
  },
  retryDelivery: retryNetfactDelivery,
  discardDelivery: discardNetfactDelivery,
  async listConnections() {
    const connections = await listConnections();
    const profiles = [
      ...new Set(
        connections.map(
          (connection) => connection.device_profile || "autodetect",
        ),
      ),
    ];
    const catalogs = new Map(
      await Promise.all(
        profiles.map(
          async (profile) =>
            [
              profile,
              (await listShowObjects({ deviceProfile: profile })).objects.map(
                (object) => object.object,
              ),
            ] as const,
        ),
      ),
    );
    return connections.map((connection) => ({
      name: connection.name,
      enabled: connection.enabled !== false,
      profile: connection.device_profile ?? null,
      collectionKinds:
        catalogs.get(connection.device_profile || "autodetect") ?? [],
      groups: connection.groups ?? [],
      labels: connection.labels ?? [],
    }));
  },
  upsertBinding: upsertNetfactBinding,
  disableBinding: disableNetfactBinding,
  listRules: listNetfactRules,
  inheritBinding: inheritNetfactBinding,
  async listSelectorOptions() {
    const [groups, labels] = await Promise.all([
      listInventoryGroups(),
      listInventoryLabels(),
    ]);
    return {
      groups: groups.map((group) => group.name),
      labels: labels.map((label) => label.name),
    };
  },
  upsertRule: upsertNetfactRule,
  disableRule: disableNetfactRule,
  previewRule: previewNetfactRule,
};
