import { describe, expect, it } from "vitest";
import { escapeHtml, textNode } from "./safeHtml";

describe("safe HTML for Leaflet", () => {
  it("shows markup as text", () => {
    const hostile = "<STYLE>*{DISPLAY:NONE}";
    const el = textNode(hostile);
    expect(el.children).toHaveLength(0);
    expect(el.textContent).toBe(hostile);
    expect(escapeHtml(`<a href="x">&'`)).toBe("&#60;a href=&#34;x&#34;&#62;&#38;&#39;");
  });
});
