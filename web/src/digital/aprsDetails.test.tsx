import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { describeEvent } from "../decoders/render";
import { parseEvent, type DecoderEvent } from "../decoders/events";
import { AprsMapView } from "./AprsMapView";
import { NO_DEF, addDefinition, telemetryRows, weatherRows } from "./aprsText";
import { aprsStations } from "./aprsStations";

vi.mock("./AprsMap", () => ({ AprsMap: () => <div /> }));

const NOW = 1_790_000_000_000;
beforeEach(() => {
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval", "Date"] });
  vi.setSystemTime(NOW);
  window.localStorage.clear();
});
afterEach(() => vi.useRealTimers());

let nextId = 1;
const packet = (agoMs: number, data: Record<string, unknown>): DecoderEvent => {
  const e = parseEvent({
    id: nextId++,
    ts_ms: NOW - agoMs,
    device: "dev0",
    vfo: 1,
    freq_hz: 144_800_000,
    mode: null,
    kind: "aprs.packet",
    source: "org.superhet.decoder.aprs",
    value: "",
    meta: { instance: "i-1", data: { dest: "APRS", path: [], info: "", ...data } },
  });
  if (!e) throw new Error("fixture");
  return e;
};

const EVENTS = [
  packet(90_000, { source: "WX1", type: "status", status: "Station on the hill" }),
  packet(80_000, {
    source: "WX1",
    type: "position",
    lat: 52.5,
    lon: 13.4,
    symbol: "/_",
    weather: { temperature_c: -21.7, wind_kmh: 6.4 },
    device: "Dire Wolf",
  }),
  packet(70_000, {
    source: "WX1",
    type: "message",
    addressee: "WX1",
    message: "PARM.Battery",
    telemetry_def: { kind: "PARM", names: ["Battery"] },
  }),
  packet(60_000, {
    source: "WX1",
    type: "telemetry",
    telemetry: { seq: "005", analog: [199] },
  }),
  packet(50_000, { source: "BOB-1", type: "message", addressee: "WX1", message: "hello" }),
  packet(40_000, {
    source: "SOS-9",
    type: "mic-e",
    lat: 52.6,
    lon: 13.5,
    mice_status: "Emergency",
    emergency: true,
  }),
  packet(30_000, {
    source: "GATE",
    third_party: { source: "FAR-1" },
    type: "position",
    lat: 53,
    lon: 14,
  }),
];

describe("APRS station details", () => {
  it("joins the packets without a position to their station", () => {
    const stations = aprsStations(EVENTS, NOW);
    expect(stations.map((s) => s.id)).toEqual(["FAR-1", "SOS-9", "WX1"]);
    const wx = stations[2];
    expect(wx?.status).toBe("Station on the hill");
    expect(wx?.weather?.data.temperature_c).toBe(-21.7);
    expect(wx?.telemetryDef.names).toEqual(["Battery"]);
    expect(wx?.messages).toEqual([
      expect.objectContaining({ dir: "in", peer: "BOB-1", text: "hello" }),
    ]);
    expect(stations[0]?.gateway).toBe("GATE");
    expect(stations[1]?.emergencyMs).toBe(NOW - 40_000);
  });

  it("clears an emergency with the next ordinary position", () => {
    const later = packet(1000, { source: "SOS-9", type: "mic-e", lat: 52.6, lon: 13.5 });
    const sos = aprsStations([...EVENTS, later], NOW).find((s) => s.id === "SOS-9");
    expect(sos?.emergencyMs).toBeNull();
  });

  it("shows emergencies, weather, telemetry and messages with distance", async () => {
    window.localStorage.setItem(
      "superhet.adsb.receiver.v1",
      JSON.stringify({ lat: "52.5", lon: "13.4" }),
    );
    render(<AprsMapView events={EVENTS} />);
    await act(() => vi.advanceTimersByTimeAsync(0));
    expect(screen.getByTestId("aprs-emergency")).toHaveTextContent("SOS-9");
    fireEvent.click(screen.getByRole("button", { name: /^WX1/ }));
    const details = screen.getByTestId("aprs-details");
    expect(details).toHaveTextContent("weather station (/_)");
    expect(details).toHaveTextContent("0.0 km");
    expect(within(details).getByRole("region", { name: "Weather" })).toHaveTextContent("-21.7 °C");
    expect(within(details).getByRole("region", { name: "Telemetry" })).toHaveTextContent(
      "Battery199",
    );
    expect(within(details).getByRole("region", { name: "Messages" })).toHaveTextContent("hello");
  });

  it("raises the alarm for a station that has no position", async () => {
    const sos = packet(1000, {
      source: "NOPOS-1",
      type: "status",
      status: "!EMERGENCY! engine fire",
      emergency: true,
    });
    render(<AprsMapView events={[...EVENTS, sos]} />);
    await act(() => vi.advanceTimersByTimeAsync(0));
    const banner = screen.getAllByTestId("aprs-emergency").map((b) => b.textContent);
    expect(banner[0]).toContain("NOPOS-1");
    expect(banner[0]).toContain("No position: !EMERGENCY! engine fire");
  });

  it("asks for the receiver position when none is known", async () => {
    render(<AprsMapView events={EVENTS} />);
    await act(() => vi.advanceTimersByTimeAsync(0));
    fireEvent.click(screen.getByRole("button", { name: /Set receiver position/ }));
    fireEvent.change(screen.getByLabelText("Receiver latitude"), { target: { value: "52.5" } });
    fireEvent.change(screen.getByLabelText("Receiver longitude"), { target: { value: "13.4" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(screen.getByRole("button", { name: /^SOS-9/ })).toHaveTextContent("km");
  });

  it("scales telemetry with the station's equations", () => {
    let def = addDefinition(NO_DEF, { kind: "EQNS", coefficients: [0, 5.2, 0] });
    def = addDefinition(def, { kind: "UNIT", units: ["v/100"] });
    // The protocol reference: 199 is 1034.8 hundredths of a volt.
    expect(telemetryRows({ analog: [199] }, def)).toEqual([["Analog 1", "1034.8 v/100"]]);
    expect(weatherRows(undefined)).toEqual([]);
  });

  it("marks an emergency in the event log and still shows old events", () => {
    const view = describeEvent(EVENTS[5] as DecoderEvent);
    expect(view.tone).toBe("danger");
    expect(view.tags[0]).toBe("EMERGENCY");
    const old = describeEvent(packet(1, { source: "OLD", type: "position", lat: 1, lon: 2 }));
    expect(old.tone).toBe("success");
  });
});
