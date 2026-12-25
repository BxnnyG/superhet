import { describe, expect, it } from "vitest";
import {
  adscFields,
  adscPosition,
  frameFields,
  messageFields,
  radioFields,
  xidFields,
  xidPosition,
} from "./fields";
import { labelText } from "./labels";

const values = (fields: { label: string; value: string }[]) =>
  Object.fromEntries(fields.map((f) => [f.label, f.value]));

const ADSC = {
  decoded: {
    arinc622: {
      msg_type: "adsc_msg",
      adsc: {
        tags: [
          { basic_report: { lat: 50.5, lon: 8.25, alt: 35000 } },
          {
            earth_ref_data: {
              true_trk_deg: 90,
              true_trk_valid: true,
              gnd_spd_kts: 450,
              vspd_ftmin: 0,
            },
          },
          { air_ref_data: { true_hdg_deg: 95, true_hdg_valid: false, spd_mach: 0.82 } },
          {
            meteo_data: {
              wind_spd_kts: 40,
              wind_dir_true_deg: 270,
              wind_dir_valid: true,
              temp_c: -52,
            },
          },
          { predicted_route: { next_wpt: { lat: 51, lon: 9, alt: 36000 } } },
        ],
      },
    },
  },
};

describe("datalink fields", () => {
  it("lists block bookkeeping and flight phase times", () => {
    const got = values(
      messageFields({
        depa: "EDDM",
        dsta: "EDDF",
        eta: "1215",
        gtout: "1000",
        wloff: "1010",
        wlin: "1250",
        gtin: "1300",
        mode: "2",
        block_id: "3",
        ack: "!",
        msgno_seq: "A",
        sublabel: "DF",
        mfi: "B6",
        more: true,
        end: true,
        reassembly: "complete",
        errors_corrected: 0,
      }),
    );
    expect(got["Out of gate"]).toBe("10:00 UTC");
    expect(got.ETA).toBe("12:15 UTC");
    expect(got.Acknowledges).toBe("negative acknowledgement");
    expect(got["Errors corrected"]).toBe("0");
    expect(Object.keys(got)).toHaveLength(17);
  });

  it("lists nothing for absent fields", () => {
    for (const of of [messageFields, radioFields, frameFields, xidFields, adscFields]) {
      expect(of({})).toEqual([]);
    }
    expect(adscPosition({ decoded: { x25: {} } })).toBeNull();
    expect(xidPosition({})).toBeNull();
  });

  it("shows radio figures and the frame", () => {
    const d = {
      level: -20,
      noise: -45,
      freq_skew: 1.2,
      burst_len_octets: 60,
      hdr_bits_fixed: 1,
      fec_corrections: 2,
      aircraft_status: "Airborne",
      frame: "I",
      cr: "Command",
      rseq: 1,
      sseq: 2,
      poll: true,
    };
    expect(values(radioFields(d)).SNR).toBe("25.0 dB (derived)");
    expect(values(radioFields(d))["Octets fixed by FEC"]).toBe("2");
    expect(values(frameFields(d))).toMatchObject({
      Aircraft: "Airborne",
      "Sequence (r / s)": "1 / 2",
      "Poll / final": "set",
    });
  });

  it("reads the XID parameters", () => {
    const d = {
      xid: {
        descr: "Ground Station Information Frame",
        gs_location: { lat: 50, lon: 8.5 },
        ac_location: { lat: 50.1, lon: 8.6, alt_ft: 35000 },
        dst_airport: "EGLL",
        nearest_airport_id: "EDDF",
        airport_coverage: "EDDF",
        autotune_mhz: 136.875,
        frequencies: [{ gs: "10902A", mhz: 136.975 }],
        alternate_ground_stations: ["10902B"],
      },
    };
    const got = values(xidFields(d));
    expect(got["Ground station position"]).toBe("50.0000, 8.5000");
    expect(got["Aircraft position"]).toBe("50.1000, 8.6000 at 35000 ft");
    expect(got["Frequencies offered"]).toBe("136.975 MHz (10902A)");
    expect(got["Alternate ground stations"]).toBe("10902B");
    expect(xidPosition(d)).toEqual({ lat: 50.1, lon: 8.6 });
  });

  it("uses the positions and weather of an ADS-C report", () => {
    expect(adscPosition(ADSC)).toEqual({ lat: 50.5, lon: 8.25 });
    const got = values(adscFields(ADSC));
    expect(got["ADS-C position"]).toBe("50.5000, 8.2500 at 35000 ft");
    expect(got["ADS-C wind"]).toBe("270° at 40 kt");
    expect(got["ADS-C ground speed"]).toBe("450 kt");
    expect(got["ADS-C true heading"]).toBeUndefined();
    expect(got["Next waypoint"]).toBe("51.0000, 9.0000 at 36000 ft");
  });

  it("knows the common labels", () => {
    expect(labelText("B6")).toBe("ADS report");
    expect(labelText("_\u007f")).toBe("No information to transmit");
    expect(labelText("ZZ")).toBeNull();
  });
});
