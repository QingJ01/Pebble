import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import AboutTab from "../../../src/features/settings/AboutTab";
import { profileLocalStorage } from "../../../src/lib/profileStorage";
import { useUIStore } from "../../../src/stores/ui.store";

vi.mock("react-i18next", async (importOriginal) => ({
  ...(await importOriginal<typeof import("react-i18next")>()),
  useTranslation: () => ({
    t: (key: string, fallback?: unknown, options?: Record<string, string>) =>
      (typeof fallback === "string" ? fallback : key).replace(/\{\{(\w+)\}\}/g, (_, name) => options?.[name] ?? ""),
  }),
}));

vi.mock("@tauri-apps/api/app", () => ({ getVersion: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const mockInvoke = vi.mocked(invoke);

describe("AboutTab updates", () => {
  beforeEach(() => {
    vi.mocked(getVersion).mockReset().mockResolvedValue("0.3.0");
    useUIStore.setState({ autoCheckUpdates: true });
    mockInvoke.mockReset();
    mockInvoke.mockImplementation((command) => {
      if (command === "check_for_update") {
        return Promise.resolve({
          current_version: "0.3.0",
          latest_version: "0.4.0",
          release_url: "https://github.com/QingJ01/Pebble/releases/tag/v0.4.0",
          is_newer: true,
        });
      }
      return Promise.resolve(null);
    });
  });

  it("checks against the backend's own version and links to the release", async () => {
    render(<AboutTab />);
    fireEvent.click(screen.getByRole("button", { name: "Check for updates" }));

    expect(await screen.findByText("New version available: 0.4.0")).toBeTruthy();
    // No version from the page: it may not be known yet.
    expect(mockInvoke).toHaveBeenCalledWith("check_for_update");
    fireEvent.click(screen.getByRole("button", { name: "Download" }));
    expect(mockInvoke).toHaveBeenCalledWith("open_external_url", {
      url: "https://github.com/QingJ01/Pebble/releases/tag/v0.4.0",
    });
  });

  it("shows no made-up version when it can't be read", async () => {
    vi.mocked(getVersion).mockRejectedValue(new Error("no app"));
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    render(<AboutTab />);
    await waitFor(() => expect(warn).toHaveBeenCalled());
    expect(screen.getByText("Version ...")).toBeTruthy();
    expect(screen.queryByText(/0\.3\.0/)).toBeNull();

    // A check learns it from the backend.
    fireEvent.click(screen.getByRole("button", { name: "Check for updates" }));
    expect(await screen.findByText("Version 0.3.0")).toBeTruthy();
    warn.mockRestore();
  });

  it("turns the automatic check off and on, on by default", () => {
    render(<AboutTab />);
    const toggle = screen.getByLabelText("Check for updates automatically") as HTMLInputElement;
    expect(toggle.checked).toBe(true);
    fireEvent.click(toggle);
    expect(useUIStore.getState().autoCheckUpdates).toBe(false);
    expect(profileLocalStorage.getItem("pebble-auto-check-updates")).toBe("false");
    fireEvent.click(toggle);
    expect(useUIStore.getState().autoCheckUpdates).toBe(true);
  });
});
