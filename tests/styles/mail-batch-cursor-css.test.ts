import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const css = readFileSync(join(process.cwd(), "src", "components", "mail-list.css"), "utf8");

describe("mail list batch cursor (#147)", () => {
  it("marks the cursor row only while the list has focus, where x acts on it", () => {
    const selectors = (css.replace(/\/\*[\s\S]*?\*\//g, "").match(/[^{}]+(?=\{)/g) ?? [])
      .flatMap((list) => list.split(","))
      .map((selector) => selector.trim())
      .filter((selector) => selector.includes(".message-list-row--cursor"));
    expect(selectors.length).toBeGreaterThan(0);
    for (const selector of selectors) {
      expect(selector).toMatch(/^\.message-list-scroll:focus-within \.message-list-row--cursor/);
    }
  });

  it("leaves the pressed colour to an unchecked cursor row", () => {
    expect(css).toMatch(/\.message-list-row--cursor\[aria-selected="false"\]:not\(:active\)\s*\{[^}]*background-color:/);
  });
});
