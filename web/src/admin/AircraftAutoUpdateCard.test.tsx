import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { autoUpdateRaw, fakeAdsbApi } from "../adsb/testing";
import { AircraftAutoUpdateCard } from "./AircraftAutoUpdateCard";

beforeEach(() => vi.useFakeTimers({ toFake: ["setInterval", "clearInterval", "setTimeout"] }));
afterEach(() => vi.useRealTimers());

const flush = () => act(() => vi.advanceTimersByTimeAsync(0));

describe("AircraftAutoUpdateCard", () => {
  it("shows the default weekly schedule, the next check and the last result", async () => {
    const { api } = fakeAdsbApi();
    render(<AircraftAutoUpdateCard api={api} />);
    await flush();
    expect(screen.getByLabelText("Check for a newer database")).toHaveValue("weekly");
    expect(screen.getByTestId("aircraft-auto-next")).toHaveTextContent("Next check:");
    expect(screen.getByTestId("aircraft-auto-last")).toHaveTextContent("Up to date");
    // No daily option: the source only changes once a week.
    expect(screen.queryByRole("option", { name: /daily/i })).toBeNull();
    expect(screen.getByText(/once a week/)).toBeInTheDocument();
  });

  it("saves a new mode", async () => {
    const { api } = fakeAdsbApi();
    render(<AircraftAutoUpdateCard api={api} />);
    await flush();
    fireEvent.change(screen.getByLabelText("Check for a newer database"), {
      target: { value: "off" },
    });
    await flush();
    expect(api.setAutoUpdate).toHaveBeenCalledWith("off");
    expect(screen.getByLabelText("Check for a newer database")).toHaveValue("off");
  });

  it("explains a failed check and that the old database is kept", async () => {
    const { api, state } = fakeAdsbApi();
    state.auto = autoUpdateRaw({
      last_result: "failed",
      message: "the server answered 503 Service Unavailable",
      failures: 3,
      last_success_ms: 1_788_000_000_000,
    });
    render(<AircraftAutoUpdateCard api={api} />);
    await flush();
    const last = screen.getByTestId("aircraft-auto-last");
    expect(last).toHaveTextContent("Failed");
    expect(last).toHaveTextContent("503");
    expect(last).toHaveTextContent("3 failed checks in a row");
    expect(last).toHaveTextContent("was not changed");
    expect(last).toHaveTextContent("Last successful check");
  });

  it("says why nothing is scheduled for an imported file or an empty database", async () => {
    const { api, state } = fakeAdsbApi();
    state.auto = autoUpdateRaw({
      mode: "off",
      eligible: false,
      installed: false,
      last_result: null,
      next_run_ms: null,
    });
    render(<AircraftAutoUpdateCard api={api} />);
    await flush();
    expect(screen.getByText(/No database is installed/)).toBeInTheDocument();
    expect(screen.queryByTestId("aircraft-auto-next")).toBeNull();
    expect(screen.queryByTestId("aircraft-auto-last")).toBeNull();
  });
});
