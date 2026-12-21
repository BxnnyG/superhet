import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { MarkdownLite, parseInline, parseMarkdownLite, safeHref } from "./markdownLite";

describe("markdown-lite", () => {
  it("accepts only http and https link targets", () => {
    expect(safeHref("https://github.com/x")).toBe("https://github.com/x");
    expect(safeHref("http://localhost:1/y")).toBe("http://localhost:1/y");
    for (const bad of ["javascript:alert(1)", "data:text/html,x", "//evil.example", "nope", ""]) {
      expect(safeHref(bad)).toBeNull();
    }
  });

  it("parses headings, lists and paragraphs", () => {
    const blocks = parseMarkdownLite("## New\n\n- one\n- two\n\nSome text\nover two lines\n");
    expect(blocks.map((b) => b.t)).toEqual(["heading", "list", "paragraph"]);
    const para = blocks[2];
    expect(para?.t === "paragraph" && para.inline[0]).toEqual({
      t: "text",
      s: "Some text over two lines",
    });
  });

  it("parses inline bold, code, links and bare urls", () => {
    expect(parseInline("a **b** `c` [d](https://x.y/z) https://e.f")).toEqual([
      { t: "text", s: "a " },
      { t: "bold", s: "b" },
      { t: "text", s: " " },
      { t: "code", s: "c" },
      { t: "text", s: " " },
      { t: "link", s: "d", href: "https://x.y/z" },
      { t: "text", s: " " },
      { t: "link", s: "https://e.f", href: "https://e.f/" },
    ]);
  });

  it("renders markup as text and never as elements", () => {
    const { container } = render(
      <MarkdownLite
        text={`Try <img src=x onerror="alert(1)"> and <script>alert(2)</script>\n\n[bad](javascript:alert(3))`}
      />,
    );
    expect(container.querySelector("img")).toBeNull();
    expect(container.querySelector("script")).toBeNull();
    expect(container.querySelector("a")).toBeNull();
    expect(screen.getByTestId("markdown-lite").textContent).toContain("<script>alert(2)</script>");
  });

  it("opens links safely in a new tab", () => {
    render(<MarkdownLite text="[notes](https://github.com/BxnnyG/superhet/releases)" />);
    const link = screen.getByRole("link", { name: "notes" });
    expect(link).toHaveAttribute("target", "_blank");
    expect(link.getAttribute("rel")).toContain("noopener");
  });
});
