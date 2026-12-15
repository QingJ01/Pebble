import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

function read(...parts: string[]) {
  return readFileSync(resolve(process.cwd(), ...parts), "utf8").replace(/\r\n/g, "\n");
}

describe("Linux package configuration (#116)", () => {
  const linuxConfig = JSON.parse(read("src-tauri", "tauri.linux.conf.json"));

  it("packages Linux builds as pebble-mail", () => {
    expect(linuxConfig.productName).toBe("Pebble Mail");
    expect(linuxConfig.mainBinaryName).toBe("pebble-mail");
  });

  it("lets the deb replace only the old 0.x pebble package", () => {
    // Not Fedora's ACME test server, which is also called pebble (2.x).
    expect(linuxConfig.bundle.linux.deb.conflicts).toEqual(["pebble (<< 1)"]);
    expect(linuxConfig.bundle.linux.deb.replaces).toEqual(["pebble (<< 1)"]);
  });

  it("publishes Linux packages under space-free names", () => {
    const releaseWorkflow = read(".github", "workflows", "release.yml");
    const rename = releaseWorkflow.indexOf('name="${name/#Pebble Mail/pebble-mail}"');
    const spaceCheck = releaseWorkflow.indexOf('if [[ "$name" == *" "* ]]; then');
    const linuxChecksums = releaseWorkflow.indexOf('hash="$(sha256sum "$file"', rename);

    expect(rename).toBeGreaterThan(0);
    expect(spaceCheck).toBeGreaterThan(rename);
    expect(releaseWorkflow).toContain('cp "$package" "$artifact_dir/$name"');
    // Renamed before the .sha256 files are written, so they name the published file.
    expect(linuxChecksums).toBeGreaterThan(spaceCheck);
  });

  it("keeps the Linux autostart entry at its old name", () => {
    // tauri-plugin-autostart names the entry after productName otherwise, which
    // would orphan existing ~/.config/autostart/Pebble.desktop entries.
    const lib = read("src-tauri", "src", "lib.rs");
    const migration = read("src-tauri", "src", "linux_migration.rs");

    expect(lib).toContain("tauri_plugin_autostart::Builder::new()");
    expect(lib).toContain('.app_name("Pebble")');
    // The startup refresh reads the same file.
    expect(migration).toContain('.join(".config/autostart/Pebble.desktop")');
  });
});
