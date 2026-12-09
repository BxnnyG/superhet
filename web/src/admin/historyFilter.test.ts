import { describe, expect, it } from "vitest";
import { createHistoryApi, filterQuery } from "./historyApi";
import {
  EMPTY_HISTORY_FORM,
  activeHistoryFilters,
  historyProblem,
  mhzToHz,
  shortSource,
  toHistoryFilter,
} from "./historyFilter";

const NOW = 1_700_000_000_000;

describe("history filter form", () => {
  it("turns the preset range into a start time and keeps the order", () => {
    expect(toHistoryFilter(EMPTY_HISTORY_FORM, NOW)).toEqual({
      fromMs: NOW - 7 * 24 * 3_600_000,
      order: "newest",
    });
    expect(toHistoryFilter({ ...EMPTY_HISTORY_FORM, range: "all", order: "oldest" }, NOW)).toEqual({
      order: "oldest",
    });
  });

  it("converts MHz to Hz and accepts a decimal comma", () => {
    expect(mhzToHz("439.9875")).toBe(439_987_500);
    expect(mhzToHz("439,9875")).toBe(439_987_500);
    expect(mhzToHz(" 1090 ")).toBe(1_090_000_000);
    for (const bad of ["", "abc", "-1", "1.2.3", "1e6"]) expect(mhzToHz(bad)).toBeNull();
  });

  it("builds the filter from every field", () => {
    const f = toHistoryFilter(
      {
        ...EMPTY_HISTORY_FORM,
        range: "all",
        source: "org.superhet.decoder.pocsag",
        kind: "pocsag.message",
        device: "dev0",
        vfo: "2",
        freqMin: "439.9",
        freqMax: "440.1",
        text: " alarm ",
        identifier: " 1234 ",
      },
      NOW,
    );
    expect(f).toEqual({
      order: "newest",
      source: "org.superhet.decoder.pocsag",
      kind: "pocsag.message",
      device: "dev0",
      vfo: 2,
      freqMinHz: 439_900_000,
      freqMaxHz: 440_100_000,
      text: "alarm",
      identifier: "1234",
    });
    const q = filterQuery(f);
    expect(q.get("source")).toBe("org.superhet.decoder.pocsag");
    expect(q.get("dev")).toBe("dev0");
    expect(q.get("freq_min")).toBe("439900000");
    expect(q.get("q")).toBe("alarm");
    expect(q.get("id")).toBe("1234");
    expect(q.has("from")).toBe(false);
  });

  it("reports problems the server would reject", () => {
    expect(historyProblem(EMPTY_HISTORY_FORM)).toBeNull();
    expect(historyProblem({ ...EMPTY_HISTORY_FORM, vfo: "x" })).toMatch(/VFO/);
    expect(historyProblem({ ...EMPTY_HISTORY_FORM, freqMin: "abc" })).toMatch(/MHz/);
    expect(historyProblem({ ...EMPTY_HISTORY_FORM, freqMin: "5", freqMax: "4" })).toMatch(/below/);
    expect(
      historyProblem({
        ...EMPTY_HISTORY_FORM,
        range: "custom",
        from: "2026-12-02T10:00",
        to: "2026-12-01T10:00",
      }),
    ).toMatch(/after the start/);
  });

  it("counts the filters that are set", () => {
    expect(activeHistoryFilters(EMPTY_HISTORY_FORM)).toBe(0);
    expect(
      activeHistoryFilters({ ...EMPTY_HISTORY_FORM, range: "all", device: "d", text: "x" }),
    ).toBe(3);
  });

  it("shortens first-party plugin ids only", () => {
    expect(shortSource("org.superhet.decoder.pocsag")).toBe("pocsag");
    expect(shortSource("core")).toBe("core");
    expect(shortSource("com.example.x")).toBe("com.example.x");
  });

  it("builds export URLs for the current filter, with the Excel flavours", () => {
    const api = createHistoryApi();
    const f = { source: "core", order: "oldest" as const };
    expect(api.exportUrl(f, "csv")).toBe(
      "/api/v1/admin/decoder-history/export.csv?source=core&order=oldest",
    );
    expect(api.exportUrl(f, "csv", "excel")).toContain("bom=1");
    const de = api.exportUrl(f, "csv", "excel-de");
    expect(de).toContain("bom=1");
    expect(de).toContain("delimiter=semicolon");
    // JSON Lines has no BOM or delimiter.
    expect(api.exportUrl(f, "jsonl", "excel-de")).toBe(
      "/api/v1/admin/decoder-history/export.jsonl?source=core&order=oldest",
    );
    expect(api.exportUrl({}, "jsonl")).toBe("/api/v1/admin/decoder-history/export.jsonl");
  });
});
