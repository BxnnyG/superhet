import { describe, expect, it } from "vitest";
import { parseEvent, type DecoderEvent } from "../decoders/events";
import { MAX_ADDRESSES, MAX_MESSAGES, pagerAddresses } from "./model";

let nextId = 0;
function page(kind: string, data: Record<string, unknown>): DecoderEvent {
  const id = ++nextId;
  const e = parseEvent({
    id,
    ts_ms: 1_800_000_000_000 + id,
    device: "dev0",
    kind,
    source: "org.superhet.decoder.pocsag",
    value: "x",
    meta: { data },
  });
  if (!e) throw new Error("fixture");
  return e;
}

describe("pagerAddresses", () => {
  it("counts per address with functions, baud rates and the last message", () => {
    const list = pagerAddresses([
      page("pocsag.message", { address: 8, function: 0, baud: 512, message: "1" }),
      page("pocsag.message", { address: 8, function: 3, baud: 1200, message: "2" }),
      page("pocsag.message", { address: null, message: "continuation" }),
    ]);
    expect(list).toHaveLength(1);
    expect(list[0]).toMatchObject({ count: 2, functions: [0, 3], bauds: [512, 1200] });
    expect(list[0]?.messages[0]?.message).toBe("2");
  });

  it("gives a FLEX group page to every capcode and keeps fragment facts", () => {
    const list = pagerAddresses([
      page("flex.message", {
        capcode: 10,
        capcodes: [10, 11],
        baud: 1600,
        fragment: "more",
        message_number: 4,
        message: "part",
      }),
    ]);
    expect(list.map((a) => a.address).sort()).toEqual([10, 11]);
    expect(list[0]?.messages[0]).toMatchObject({ fragment: "more", number: 4 });
  });

  it("caps addresses and messages", () => {
    const many = Array.from({ length: MAX_ADDRESSES + 3 }, (_, i) =>
      page("pocsag.message", { address: i, message: "m" }),
    );
    expect(pagerAddresses(many)).toHaveLength(MAX_ADDRESSES);
    const chatty = Array.from({ length: MAX_MESSAGES + 5 }, () =>
      page("pocsag.message", { address: 1, message: "m" }),
    );
    const [a] = pagerAddresses(chatty);
    expect(a?.count).toBe(MAX_MESSAGES + 5);
    expect(a?.messages).toHaveLength(MAX_MESSAGES);
  });
});
