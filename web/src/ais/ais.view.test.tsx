import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AisMapView } from "./AisMapView";
import type { AisApi } from "./history";
import { EVER_GIVEN, NOW, report } from "./testing";

// Leaflet needs a real layout; the map has its own code. The (mocked) map loads nothing.
const mapProps = vi.fn();
vi.mock("./AisMap", () => ({
  AisMap: (props: { vessels: { mmsi: number }[]; selected: number | null }) => {
    mapProps(props);
    return <div data-testid="map">{props.vessels.map((v) => v.mmsi).join(",")}</div>;
  },
}));

beforeEach(() => {
  window.localStorage.clear();
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval", "Date"] });
  vi.setSystemTime(NOW);
  mapProps.mockClear();
});
afterEach(() => vi.useRealTimers());

const flush = () => act(() => vi.advanceTimersByTimeAsync(0));
/** The panel waits a moment before it asks for the history (real timers: only Date is faked). */
const settle = () =>
  act(async () => {
    await new Promise((r) => setTimeout(r, 350));
  });

const noHistory: AisApi = { history: () => Promise.resolve(null) };

const rowIds = (): (string | undefined)[] =>
  within(screen.getByRole("list", { name: "Vessels" }))
    .getAllByRole("button")
    .map((b) => b.dataset.testid?.replace("ais-row-", ""));

describe("AisMapView list and map", () => {
  it("lists vessels newest first and draws the ones with a position", async () => {
    render(
      <AisMapView
        events={[
          report(120_000, { mmsi: 211000001, name: "OLD", lat: 54, lon: 8, sog_kn: 3 }),
          report(5_000, { mmsi: 211000002, name: "NEW", lat: 54.1, lon: 8.1, sog_kn: 10.2 }),
          report(1_000, { mmsi: 211000003, name: "NO FIX" }),
        ]}
      />,
    );
    await flush();
    expect(rowIds()).toEqual(["211000003", "211000002", "211000001"]);
    const row = screen.getByTestId("ais-row-211000002");
    expect(row).toHaveTextContent("NEW");
    expect(row).toHaveTextContent("10.2 kn");
    expect(screen.getByTestId("ais-count")).toHaveTextContent("3 vessels");
    expect(screen.getByTestId("map")).toHaveTextContent("211000003,211000002,211000001");
  });

  it("filters by search text", async () => {
    render(
      <AisMapView
        events={[
          report(1000, { mmsi: 211000001, name: "ANNA", lat: 54, lon: 8 }),
          report(1000, { mmsi: 211000002, name: "BERTA", lat: 54, lon: 8 }),
        ]}
      />,
    );
    await flush();
    fireEvent.change(screen.getByRole("searchbox", { name: "Search vessels" }), {
      target: { value: "bert" },
    });
    expect(screen.getByTestId("map")).toHaveTextContent("211000002");
    expect(screen.getByTestId("map")).not.toHaveTextContent("211000001");
  });

  it("filters by type and by moving or moored, and sorts", async () => {
    render(
      <AisMapView
        events={[
          report(1000, {
            mmsi: 211000001,
            name: "ANNA",
            ship_type: 70,
            lat: 54,
            lon: 8,
            sog_kn: 11,
          }),
          report(1000, {
            mmsi: 211000002,
            name: "BERTA",
            ship_type: 80,
            lat: 54,
            lon: 8,
            sog_kn: 0.1,
          }),
          report(1000, {
            mmsi: 211000003,
            name: "CARLA",
            ship_type: 70,
            lat: 54,
            lon: 8,
            sog_kn: 6,
            status: 1,
          }),
          report(1000, {
            mmsi: 211000004,
            name: "DORA",
            class: "B",
            ship_type: 36,
            lat: 54,
            lon: 8,
          }),
        ]}
      />,
    );
    await flush();
    expect(rowIds()).toHaveLength(4);
    const type = () => screen.getByRole("combobox", { name: "Vessel type" });
    const motion = () => screen.getByRole("combobox", { name: "Movement" });

    fireEvent.change(type(), { target: { value: "cargo" } });
    expect(rowIds().sort()).toEqual(["211000001", "211000003"]);
    expect(screen.getByTestId("ais-count")).toHaveTextContent("2 of 4 vessels");
    expect(screen.getByTestId("map")).toHaveTextContent("211000001,211000003");

    // CARLA says "at anchor" although she reports 6 kn: moored, not under way.
    fireEvent.change(motion(), { target: { value: "moving" } });
    expect(rowIds()).toEqual(["211000001"]);
    fireEvent.change(motion(), { target: { value: "moored" } });
    expect(rowIds()).toEqual(["211000003"]);

    fireEvent.change(type(), { target: { value: "all" } });
    expect(rowIds().sort()).toEqual(["211000002", "211000003"]);
    fireEvent.change(motion(), { target: { value: "all" } });
    fireEvent.change(screen.getByRole("combobox", { name: "Sort vessels" }), {
      target: { value: "speed" },
    });
    expect(rowIds()).toEqual(["211000001", "211000003", "211000002", "211000004"]);
    fireEvent.change(screen.getByRole("combobox", { name: "Sort vessels" }), {
      target: { value: "name" },
    });
    expect(rowIds()).toEqual(["211000001", "211000002", "211000003", "211000004"]);

    fireEvent.change(screen.getByRole("searchbox", { name: "Search vessels" }), {
      target: { value: "nobody" },
    });
    expect(screen.getByText("No vessel matches the filter.")).toBeInTheDocument();
  });

  it("says so while no vessel has a position", async () => {
    render(<AisMapView events={[report(1000, { mmsi: 211000009 })]} />);
    await flush();
    expect(
      screen.getByText("No vessel matches (or none has sent a position)."),
    ).toBeInTheDocument();
  });

  it("expands to the whole screen and back", async () => {
    render(
      <AisMapView events={[report(1000, { mmsi: 211000001, name: "ANNA", lat: 54, lon: 8 })]} />,
    );
    await flush();
    expect(screen.queryByRole("dialog", { name: "AIS vessels" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Expand" }));
    const dialog = screen.getByRole("dialog", { name: "AIS vessels" });
    expect(dialog).toHaveTextContent("1 heard");
    expect(dialog).toHaveTextContent("1 on map");
    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: "AIS vessels" })).toBeNull();
  });

  it("switches the speed unit and remembers it", async () => {
    render(
      <AisMapView
        events={[
          report(60_000, { ...EVER_GIVEN, lat: 52.0, lon: 4.1 }),
          report(10_000, EVER_GIVEN),
        ]}
        api={noHistory}
      />,
    );
    await flush();
    expect(screen.getByTestId("ais-row-244670316")).toHaveTextContent("12.3 kn");
    fireEvent.click(screen.getByRole("radio", { name: "km/h" }));
    expect(screen.getByTestId("ais-row-244670316")).toHaveTextContent("22.8 km/h");
    expect(window.localStorage.getItem("superhet.ais.units.v1")).toBe("kmh");
    fireEvent.click(screen.getByTestId("ais-row-244670316"));
    const panel = screen.getByTestId("ais-details");
    expect(panel).toHaveTextContent("22.8 km/h");
    expect(panel).toHaveTextContent("under 1 km/h");
  });
});

describe("the vessel panel", () => {
  it("shows identity, voyage, movement and reception of the picked vessel", async () => {
    render(<AisMapView events={[report(10_000, EVER_GIVEN)]} api={noHistory} />);
    await flush();
    expect(screen.queryByTestId("ais-details")).toBeNull();
    fireEvent.click(screen.getByTestId("ais-row-244670316"));
    const panel = screen.getByTestId("ais-details");
    const d = within(panel);
    expect(d.getByRole("heading", { name: /EVER GIVEN/ })).toBeInTheDocument();
    for (const text of [
      "244670316",
      "PH1234",
      "9321483",
      "Netherlands (NL, MID 244)",
      "Ship station",
      "Dangerous goods, category X (major hazard)",
      "NLRTM",
      "24 Nov 18:30 UTC",
      "14.5 m",
      "12.3 kn",
      "270° W",
      "268°",
      "Turning to port at 3°/min",
      "52.01230, 4.12340",
      "17 messages decoded",
      "Under way using engine",
      "antenna 300 m from the bow, 100 m from the stern",
    ]) {
      expect(panel).toHaveTextContent(text);
    }
    expect(d.getByTestId("ais-hull")).toHaveAccessibleName(/400 m long, 58 m wide/);
    expect(d.getByTitle("Position report (class A, scheduled)")).toHaveTextContent("Type 1");
    expect(d.getByTitle("Static and voyage data (class A)")).toHaveTextContent("Type 5");
    expect(mapProps).toHaveBeenLastCalledWith(expect.objectContaining({ selected: 244670316 }));
    fireEvent.click(d.getByRole("button", { name: "Close details" }));
    expect(screen.queryByTestId("ais-details")).toBeNull();
    // The list is back.
    expect(screen.getByTestId("ais-row-244670316")).toBeInTheDocument();
  });

  it("links the public trackers and the map, using the IMO number where it is known", async () => {
    render(<AisMapView events={[report(10_000, EVER_GIVEN)]} api={noHistory} />);
    await flush();
    fireEvent.click(screen.getByTestId("ais-row-244670316"));
    const links = within(screen.getByRole("region", { name: "Elsewhere" })).getAllByRole("link");
    expect(links.map((a) => a.textContent)).toEqual([
      "OpenStreetMap",
      "MarineTraffic",
      "VesselFinder",
      "MyShipTracking",
    ]);
    expect(links[1]).toHaveAttribute("href", expect.stringContaining("mmsi:244670316"));
    expect(links[2]).toHaveAttribute("href", expect.stringContaining("/details/9321483"));
    for (const a of links) expect(a).toHaveAttribute("rel", "noopener noreferrer");
  });

  it("shows what the decoder history knows, or that it knows nothing", async () => {
    const seen: AisApi = {
      history: () =>
        Promise.resolve({
          events: 12,
          days: 3,
          firstMs: NOW - 3 * 86_400_000,
          lastMs: NOW - 3_600_000,
          names: [
            { name: "EVER GIVEN", events: 10, lastMs: NOW - 3_600_000 },
            { name: "EVER FORWARD", events: 2, lastMs: NOW - 2 * 86_400_000 },
          ],
        }),
    };
    const first = render(<AisMapView events={[report(10_000, EVER_GIVEN)]} api={seen} />);
    await flush();
    fireEvent.click(screen.getByTestId("ais-row-244670316"));
    expect(screen.getByTestId("ais-seen")).toHaveTextContent("Checking the history");
    await settle();
    expect(screen.getByTestId("ais-seen")).toHaveTextContent("12 history entries on 3 days");
    expect(screen.getByTestId("ais-seen")).toHaveTextContent(
      "Heard as EVER GIVEN (10), EVER FORWARD (2)",
    );
    first.unmount();

    render(
      <AisMapView events={[report(10_000, { ...EVER_GIVEN, mmsi: 244670317 })]} api={noHistory} />,
    );
    await flush();
    fireEvent.click(screen.getByTestId("ais-row-244670317"));
    await settle();
    expect(screen.getByTestId("ais-seen")).toHaveTextContent("Not in the decoder history yet");
  });

  it("reports a failing history query without breaking the panel", async () => {
    const broken: AisApi = { history: () => Promise.reject(new Error("history is down")) };
    render(
      <AisMapView events={[report(10_000, { ...EVER_GIVEN, mmsi: 244670318 })]} api={broken} />,
    );
    await flush();
    fireEvent.click(screen.getByTestId("ais-row-244670318"));
    await settle();
    expect(screen.getByTestId("ais-seen")).toHaveTextContent("History unavailable");
    expect(screen.getByTestId("ais-details")).toHaveTextContent("EVER GIVEN");
  });

  it("handles base stations, aids to navigation, SAR aircraft and class B craft", async () => {
    render(
      <AisMapView
        api={noHistory}
        events={[
          report(1000, { mmsi: 2111000, class: "base", lat: 54, lon: 8 }),
          report(1000, {
            mmsi: 992111001,
            class: "aton",
            name: "FAIRWAY 3",
            aton_type: 13,
            aton_type_text: "Port hand mark",
            lat: 54.1,
            lon: 8,
            length_m: 4,
            beam_m: 4,
          }),
          report(1000, {
            mmsi: 111211001,
            class: "sar",
            lat: 54.2,
            lon: 8,
            altitude_m: 450,
            sog_kn: 90,
            cog_deg: 120,
          }),
          report(1000, {
            mmsi: 211123456,
            class: "B",
            name: "SEGLER",
            ship_type: 36,
            ship_type_text: "Sailing",
            lat: 54.3,
            lon: 8,
            sog_kn: 5,
            length_m: 12,
            beam_m: 4,
            dim_bow_m: 8,
            dim_stern_m: 4,
            dim_port_m: 2,
            dim_starboard_m: 2,
          }),
        ]}
      />,
    );
    await flush();
    const open = (mmsi: number) => {
      fireEvent.click(screen.getByTestId(`ais-row-${mmsi}`));
      return screen.getByTestId("ais-details");
    };
    const close = (panel: HTMLElement) =>
      fireEvent.click(within(panel).getByRole("button", { name: "Close details" }));

    let panel = open(2111000);
    expect(panel).toHaveTextContent("Base station");
    expect(panel).toHaveTextContent("Coast station");
    expect(panel).toHaveTextContent("Germany");
    expect(within(panel).queryByRole("region", { name: "Movement" })).toBeNull();
    expect(within(panel).queryByRole("link", { name: "MarineTraffic" })).toBeNull();
    close(panel);

    panel = open(992111001);
    expect(panel).toHaveTextContent("Aid to navigation");
    expect(panel).toHaveTextContent("Port hand mark");
    expect(panel).toHaveTextContent("4 m × 4 m");
    expect(within(panel).queryByRole("region", { name: "Movement" })).toBeNull();
    expect(within(panel).queryByTestId("ais-hull")).toBeNull();
    close(panel);

    panel = open(111211001);
    expect(panel).toHaveTextContent("SAR aircraft");
    expect(panel).toHaveTextContent("450 m");
    expect(panel).toHaveTextContent("90.0 kn");
    expect(within(panel).queryByRole("region", { name: "Voyage" })).toBeNull();
    close(panel);

    panel = open(211123456);
    expect(panel).toHaveTextContent("Class B transponder");
    expect(panel).toHaveTextContent("Sailing");
    expect(within(panel).getByTestId("ais-hull")).toBeInTheDocument();
    expect(within(panel).queryByRole("region", { name: "Voyage" })).toBeNull();
  });

  it("draws an approximate hull when only length and beam are known", async () => {
    render(
      <AisMapView
        api={noHistory}
        events={[
          report(1000, {
            mmsi: 211000009,
            name: "OLD EVENT",
            lat: 54,
            lon: 8,
            length_m: 30,
            beam_m: 8,
          }),
        ]}
      />,
    );
    await flush();
    fireEvent.click(screen.getByTestId("ais-row-211000009"));
    const panel = screen.getByTestId("ais-details");
    expect(within(panel).getByTestId("ais-hull")).toHaveAccessibleName(/assumed amidships/);
    expect(panel).toHaveTextContent("antenna position unknown");
  });
});

describe("AisMapView full screen keyboard and focus", () => {
  const events = [report(1000, { mmsi: 211000001, name: "ANNA", lat: 54, lon: 8 })];

  it("leaves Escape to a text field", async () => {
    render(<AisMapView events={events} startExpanded />);
    await flush();
    fireEvent.keyDown(screen.getByRole("searchbox", { name: "Search vessels" }), {
      key: "Escape",
    });
    expect(screen.getByRole("dialog", { name: "AIS vessels" })).toBeInTheDocument();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("takes the focus and gives it back", async () => {
    const outside = document.body.appendChild(document.createElement("button"));
    outside.focus();
    render(<AisMapView events={events} startExpanded />);
    await flush();
    expect(screen.getByRole("dialog", { name: "AIS vessels" })).toHaveFocus();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(outside).toHaveFocus();
    outside.remove();
  });

  it("keeps the focus when a row turns into the panel and back", async () => {
    render(<AisMapView events={events} api={noHistory} />);
    await flush();
    const row = screen.getByTestId("ais-row-211000001");
    row.focus();
    fireEvent.click(row);
    expect(document.activeElement).not.toBe(document.body);
    fireEvent.click(screen.getByRole("button", { name: /back|close/i }));
    expect(screen.getByTestId("ais-row-211000001")).toHaveFocus();
  });
});
