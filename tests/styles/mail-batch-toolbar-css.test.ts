import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const css = readFileSync(join(process.cwd(), "src", "components", "mail-list.css"), "utf8");

describe("mail list batch toolbar (#142)", () => {
  it("wraps the actions onto a second row instead of squeezing the label", () => {
    expect(css).toMatch(/\.batch-toolbar\s*\{[^}]*flex-wrap:\s*wrap/);
  });

  it("clips a label that still doesn't fit rather than drawing it under the icons", () => {
    expect(css).toMatch(/\.batch-select-control span\s*\{[^}]*overflow:\s*hidden/);
    expect(css).toMatch(/\.batch-select-control span\s*\{[^}]*text-overflow:\s*ellipsis/);
  });
});
