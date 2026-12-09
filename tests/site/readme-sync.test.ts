import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const root = process.cwd();
const readmes = ["README.md", "README.zh-CN.md"];
const scripts = Object.keys(
  (JSON.parse(readFileSync(join(root, "package.json"), "utf8")) as { scripts: Record<string, string> }).scripts,
);
const crates = readdirSync(join(root, "crates"), { withFileTypes: true })
  .filter((entry) => entry.isDirectory())
  .map((entry) => entry.name);

function documentedScripts(readme: string) {
  return [...new Set([...readme.matchAll(/`pnpm ([a-z0-9:_-]+)`|^pnpm ([a-z0-9:_-]+)\r?$/gm)].map(
    (match) => match[1] ?? match[2],
  ))];
}

function missingScripts(documented: string[], available: string[]) {
  return documented.filter((script) => script !== "install" && !available.includes(script));
}

describe.each(readmes)("%s stays in sync with the repository", (name) => {
  const readme = readFileSync(join(root, name), "utf8");

  it("lists every workspace crate in the project structure", () => {
    const missing = crates.filter((crate) => !readme.includes(`${crate}/`));
    expect(missing).toEqual([]);
  });

  it("does not list a crate that no longer exists", () => {
    const listed = [...readme.matchAll(/\b(pebble-[a-z-]+)\//g)].map((match) => match[1]);
    expect(listed.filter((crate) => !crates.includes(crate))).toEqual([]);
  });

  it("only documents pnpm scripts that exist", () => {
    const documented = documentedScripts(readme);
    expect(documented.length).toBeGreaterThan(0);
    expect(missingScripts(documented, scripts)).toEqual([]);
  });

  it.each(["check:i18n", "build:windows", "build:macos", "build:linux"])(
    "detects removal of the documented %s script",
    (script) => {
      expect(missingScripts(documentedScripts(readme), scripts.filter((key) => key !== script))).toEqual([script]);
    },
  );
});
