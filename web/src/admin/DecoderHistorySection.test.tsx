import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createHistoryApi, parseOverview, parsePage, parseStats } from "./historyApi";
import type { HistoryApi } from "./historyApi";
import { DecoderHistorySection } from "./DecoderHistorySection";

beforeEach(() => vi.useFakeTimers({ toFake: ["setInterval", "clearInterval", "setTimeout"] }));
afterEach(() => vi.useRealTimers());

const flush = () => act(() => vi.advanceTimersByTimeAsync(0));

const POCSAG = "org.superhet.decoder.pocsag";

function eventRaw(id: number, over: Record<string, unknown> = {}) {
  return {
    id,
    ts_ms: 1_700_000_000_123 + id,
    device: "dev0",
    vfo: 1,
    freq_hz: 439_987_500,
    mode: null,
    kind: "pocsag.message",
    source: POCSAG,
    value: `message ${id}`,
    meta: { instance: "i1", data: { address: 1234, message: `message ${id}` } },
    ...over,
  };
}

function fakeApi(over: { next?: string | null } = {}) {
  const api = {
    page: vi.fn((_f, { cursor }: { cursor?: string }) =>
      Promise.resolve(
        parsePage({
          events:
            cursor === undefined ? [eventRaw(2), eventRaw(1)] : [eventRaw(0, { value: "older" })],
          next_cursor: cursor === undefined ? (over.next ?? "1700000000124.2") : null,
        }),
      ),
    ),
    overview: vi.fn(() =>
      Promise.resolve(
        parseOverview({
          rows: 1_234_567,
          oldest_ms: 1_699_000_000_000,
          newest_ms: 1_700_000_000_000,
          storage_bytes: 5 * 1024 ** 3,
          sources: [{ source: POCSAG, count: 1_000_000 }],
          devices: [{ device: "dev0", count: 1_234_567 }],
          kinds: [{ kind: "pocsag.message", count: 1_000_000 }],
          retention: { days: 30, max_rows: 2_000_000, env: "SUPERHET_EVENT_RETENTION_DAYS" },
        }),
      ),
    ),
    stats: vi.fn(() =>
      Promise.resolve(
        parseStats({
          total: 1_000_000,
          by_source: [{ source: POCSAG, count: 1_000_000, first_ms: 1, last_ms: 2 }],
          by_day: [
            { day: "2026-12-08", source: POCSAG, count: 600_000 },
            { day: "2026-12-07", source: POCSAG, count: 400_000 },
          ],
        }),
      ),
    ),
    exportUrl: createHistoryApi().exportUrl,
  } satisfies HistoryApi;
  return api;
}

describe("DecoderHistorySection", () => {
  it("shows what is stored, the retention and where to change it", async () => {
    render(<DecoderHistorySection api={fakeApi()} />);
    await flush();
    const overview = screen.getByTestId("history-overview");
    expect(overview).toHaveTextContent("1,234,567");
    expect(overview).toHaveTextContent("5.00 GiB");
    expect(overview).toHaveTextContent("30 days");
    expect(overview).toHaveTextContent("SUPERHET_EVENT_RETENTION_DAYS");
    expect(overview).toHaveTextContent("at most 2,000,000 events");
  });

  it("lists events with device, VFO, frequency and plugin, and shows the raw JSON", async () => {
    render(<DecoderHistorySection api={fakeApi()} />);
    await flush();
    const table = screen.getByRole("table", { name: "Decoder events" });
    const rows = within(table).getAllByRole("row");
    expect(rows).toHaveLength(3);
    expect(rows[1]).toHaveTextContent("dev0");
    expect(rows[1]).toHaveTextContent("VFO 1");
    expect(rows[1]).toHaveTextContent("439.987500 MHz");
    expect(rows[1]).toHaveTextContent("pocsag");
    expect(rows[1]).toHaveTextContent("message 2");
    fireEvent.click(screen.getByRole("button", { name: "Show details of event 2" }));
    const raw = screen.getByTestId("raw-2");
    expect(JSON.parse(raw.textContent ?? "{}")).toMatchObject({
      id: 2,
      source: POCSAG,
      meta: { data: { address: 1234 } },
    });
  });

  it("pages with the server's cursor and goes back", async () => {
    const api = fakeApi();
    render(<DecoderHistorySection api={api} />);
    await flush();
    fireEvent.click(screen.getByRole("button", { name: "Older" }));
    await flush();
    expect(api.page).toHaveBeenLastCalledWith(
      expect.anything(),
      expect.objectContaining({ cursor: "1700000000124.2" }),
      expect.anything(),
    );
    expect(screen.getByText("older")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Older" })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "Newer" }));
    await flush();
    expect(screen.getByText("message 2")).toBeInTheDocument();
  });

  it("applies filters to the table, the totals and the export links together", async () => {
    const api = fakeApi();
    render(<DecoderHistorySection api={api} />);
    await flush();
    fireEvent.change(screen.getByLabelText("Plugin"), { target: { value: POCSAG } });
    fireEvent.change(screen.getByLabelText("Device"), { target: { value: "dev0" } });
    fireEvent.change(screen.getByLabelText("Address / callsign / ICAO / MMSI"), {
      target: { value: "1234" },
    });
    fireEvent.change(screen.getByLabelText("Message contains"), { target: { value: "alarm" } });
    fireEvent.change(screen.getByLabelText("Time range"), { target: { value: "all" } });
    fireEvent.click(screen.getByRole("button", { name: /Apply filters/ }));
    await flush();
    const expected = expect.objectContaining({
      source: POCSAG,
      device: "dev0",
      identifier: "1234",
      text: "alarm",
    });
    expect(api.page).toHaveBeenLastCalledWith(expected, expect.anything(), expect.anything());
    expect(api.stats).toHaveBeenLastCalledWith(expected, expect.anything());
    const csv = screen.getByRole("link", { name: "Export CSV" });
    const href = csv.getAttribute("href") ?? "";
    expect(href).toContain("/api/v1/admin/decoder-history/export.csv?");
    expect(href).toContain("id=1234");
    expect(href).toContain("q=alarm");
    expect(href).not.toContain("from=");
    expect(href).not.toContain("cursor");
    expect(screen.getByRole("link", { name: "Export JSON Lines" })).toHaveAttribute(
      "href",
      expect.stringContaining("export.jsonl?"),
    );
  });

  it("offers the Excel flavours of the CSV export", async () => {
    render(<DecoderHistorySection api={fakeApi()} />);
    await flush();
    const csv = () => screen.getByRole("link", { name: "Export CSV" }).getAttribute("href") ?? "";
    expect(csv()).not.toContain("bom=1");
    fireEvent.change(screen.getByLabelText("CSV format"), { target: { value: "excel-de" } });
    expect(csv()).toContain("bom=1");
    expect(csv()).toContain("delimiter=semicolon");
  });

  it("shows totals per plugin and per day", async () => {
    render(<DecoderHistorySection api={fakeApi()} />);
    await flush();
    const totals = screen.getByTestId("history-totals");
    expect(totals).toHaveTextContent("1,000,000");
    expect(within(totals).getByRole("list", { name: "Events per plugin" })).toHaveTextContent(
      "pocsag · 1,000,000",
    );
    const days = within(totals).getByRole("table", { name: "Events per day" });
    expect(days).toHaveTextContent("2026-12-08");
    expect(days).toHaveTextContent("600,000");
  });

  it("does not apply an invalid form", async () => {
    const api = fakeApi();
    render(<DecoderHistorySection api={api} />);
    await flush();
    const calls = api.page.mock.calls.length;
    fireEvent.change(screen.getByLabelText("VFO"), { target: { value: "x" } });
    expect(screen.getByRole("button", { name: /Apply filters/ })).toBeDisabled();
    expect(api.page.mock.calls.length).toBe(calls);
  });
});
