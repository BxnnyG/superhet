import { expect, test } from "vitest";
import { permissionsFor } from "../auth/permissions";
import type { AuthStatus, GuestLimits } from "../auth/api";
import type { Vfo } from "./api";
import { tuneBlockReason } from "./tuneBlock";

const vfo = { id: 1, mine: true } as Vfo;

test("a guest cannot tune outside the range open to guests", () => {
  const limits = { freqMinHz: 87_500_000, freqMaxHz: 108_000_000, maxVfos: 1 } as GuestLimits;
  const perms = permissionsFor({ kind: "guest", role: "operator" } as AuthStatus, limits);
  expect(tuneBlockReason(perms, vfo, null, 98_400_000)).toBeNull();
  expect(tuneBlockReason(perms, vfo, null, 531_000)).toMatch(/outside the range/);
});
