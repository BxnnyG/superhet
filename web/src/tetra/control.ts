// Control message to a running TETRA decoder (POST /api/v1/plugin-instances/{id}/control). The
// server answers ok even for a message the plugin refuses, so the caller reads `audio` back.

import { apiFetch } from "../auth/session";
import { ApiError, httpError, readJson, type Rec } from "../spectrum/api";

export type SendControl = (instanceId: string, message: Rec) => Promise<void>;

export const sendTetraControl: SendControl = async (instanceId, message) => {
  let res: Response;
  try {
    res = await apiFetch(`/api/v1/plugin-instances/${encodeURIComponent(instanceId)}/control`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(message),
    });
  } catch (e) {
    throw new ApiError(e instanceof Error ? e.message : "network error");
  }
  const body = await readJson(res);
  if (!res.ok) throw httpError(res, body);
};
