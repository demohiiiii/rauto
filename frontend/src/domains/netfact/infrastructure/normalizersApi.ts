import {
  listNetfactNormalizers,
  registerNetfactNormalizer,
  bindNetfactNormalizer,
} from "$api/client.js";
import type { NetfactNormalizerApi } from "../model/normalizers.js";

export const normalizersApi: NetfactNormalizerApi = {
  list: listNetfactNormalizers,
  register: registerNetfactNormalizer,
  bind: bindNetfactNormalizer,
};
