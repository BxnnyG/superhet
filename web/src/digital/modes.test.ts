import { describe, expect, it } from "vitest";
import { FT8_PLUGIN_ID as FT8_ID } from "../ft8/model";
import { startable } from "../plugins/DecoderPicker";
import { instance, tetra } from "../plugins/testing";
import {
  DIGITAL_MODES,
  digitalModeOfInstance,
  digitalModeOfPlugin,
  digitalOnVfo,
  expectText,
  suggestDigital,
} from "./modes";

const MANIFESTS = import.meta.glob<string>("../../../plugins/*/plugin.toml", {
  query: "?raw",
  import: "default",
  eager: true,
});

/** What `startable` looks at, from a manifest as it is shipped. */
function shipped(toml: string) {
  const value = (key: string) => new RegExp(`^${key} = "([^"]*)"`, "m").exec(toml)?.[1] ?? "";
  const section = (name: string) => toml.split(`[${name}]`)[1] ?? "";
  return {
    ...tetra,
    id: value("id"),
    type: value("type"),
    runtimeKind: /^\s*kind = "([^"]*)"/m.exec(section("runtime"))?.[1] ?? "",
    transport: value("transport"),
    device: { ...tetra.device, exclusive: /^exclusive = true/m.test(toml) },
  };
}

describe("digital modes", () => {
  it("can all be started with the plugins as they are shipped", () => {
    const manifests = Object.values(MANIFESTS).map(shipped);
    expect(manifests.length).toBeGreaterThan(10);
    for (const mode of DIGITAL_MODES) {
      const manifest = manifests.find((m) => m.id === mode.pluginId);
      expect(manifest, mode.label).toBeDefined();
      expect(manifest !== undefined && startable(manifest), mode.label).toBe(true);
    }
    // These have their own tabs.
    for (const id of ["org.superhet.decoder.adsb", "org.superhet.decoder.dab"]) {
      expect(manifests.filter((m) => m.id === id).map(startable)).toEqual([false]);
    }
  });

  it("maps the bundled plugins to modes with a decoder-friendly VFO preset", () => {
    expect(DIGITAL_MODES.map((m) => m.id)).toEqual([
      "pocsag",
      "aprs",
      "ism",
      "m17",
      "dmr",
      "dpmr",
      "nxdn",
      "tetra",
      "drm",
      "ais",
      "acars",
      "vdl2",
      "lrpt",
      "ft8",
      "ft4",
      "wspr",
    ]);
    for (const m of DIGITAL_MODES) {
      // The weak-signal modes decode the audio of an upper-sideband receiver.
      expect(m.vfo.mode).toBe(["ft8", "ft4", "wspr"].includes(m.id) ? "usb" : "nfm");
      expect(m.vfo.squelchDbfs).toBeNull();
      // DMR, dPMR and NXDN share one plugin; the first of them stands for it.
      expect(digitalModeOfPlugin(m.pluginId)?.pluginId).toBe(m.pluginId);
    }
    // rtl_433 wants the whole signal.
    expect(DIGITAL_MODES.find((m) => m.id === "ism")?.vfo.bandwidthHz).toBe(250_000);
    expect(digitalModeOfPlugin("org.example.other")).toBeNull();
  });

  it("suggests the mode that lives on a frequency", () => {
    expect(suggestDigital(144_800_000)?.mode.id).toBe("aprs");
    expect(suggestDigital(144_390_000)?.mode.id).toBe("aprs");
    expect(suggestDigital(433_920_000)?.mode.id).toBe("ism");
    expect(suggestDigital(868_300_000)?.mode.id).toBe("ism");
    expect(suggestDigital(439_987_500)?.mode.id).toBe("pocsag");
    expect(suggestDigital(100_000_000)).toBeNull();
    // M17 has no calling frequency to suggest.
    expect(DIGITAL_MODES.find((m) => m.id === "m17")?.hints).toEqual([]);
    expect(suggestDigital(145_500_000)).toBeNull();
  });

  it("suggests FT8, FT4 and WSPR on their dial frequencies", () => {
    expect(suggestDigital(14_074_000)?.mode.id).toBe("ft8");
    expect(suggestDigital(14_080_000)?.mode.id).toBe("ft4");
    expect(suggestDigital(14_095_600)?.mode.id).toBe("wspr");
    expect(suggestDigital(144_174_000)?.mode.id).toBe("ft8");
    expect(suggestDigital(14_150_000)).toBeNull();
  });

  it("tells FT8, FT4 and WSPR instances of one plugin apart by their config", () => {
    const of = (mode: string) =>
      digitalModeOfInstance(instance({ plugin_id: FT8_ID, config: { mode } }))?.id;
    expect(of("ft8")).toBe("ft8");
    expect(of("ft4")).toBe("ft4");
    expect(of("wspr")).toBe("wspr");
    expect(digitalModeOfInstance(instance({ plugin_id: FT8_ID, config: {} }))?.id).toBe("ft8");
  });

  it("finds the digital instances of one VFO", () => {
    const list = [
      instance({ id: "a", vfo: 1 }),
      instance({ id: "b", vfo: 2 }),
      instance({ id: "c", vfo: 1, plugin_id: "org.example.other" }),
      instance({ id: "d", vfo: 1, device: "dev1" }),
    ];
    const here = digitalOnVfo(list, "dev0", 1);
    expect(here.map((h) => h.instance.id)).toEqual(["a"]);
    expect(here[0]?.mode.id).toBe("pocsag");
  });

  it("explains what to expect while nothing was decoded", () => {
    const aprs = DIGITAL_MODES.find((m) => m.id === "aprs");
    if (!aprs) throw new Error("aprs");
    const text = expectText(aprs, 144_800_000);
    expect(text).toContain("No packets yet on 144.800 MHz");
    expect(text).toContain("bursty");
  });
});
