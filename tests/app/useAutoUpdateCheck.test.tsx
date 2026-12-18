import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import {
  LAST_UPDATE_CHECK_KEY,
  NOTIFIED_UPDATE_KEY,
  UPDATE_CHECK_INTERVAL_MS,
  UPDATE_CHECK_RETRY_MS,
  UPDATE_CHECK_STARTUP_DELAY_MS,
  nextCheckDelay,
  useAutoUpdateCheck,
} from "../../src/app/useAutoUpdateCheck";
import { profileLocalStorage } from "../../src/lib/profileStorage";
import { useToastStore } from "../../src/stores/toast.store";
import { useUIStore } from "../../src/stores/ui.store";

vi.mock("react-i18next", async (importOriginal) => ({
  ...(await importOriginal<typeof import("react-i18next")>()),
  useTranslation: () => ({
    t: (key: string, fallback?: unknown, options?: Record<string, string>) =>
      (typeof fallback === "string" ? fallback : key).replace(/\{\{(\w+)\}\}/g, (_, name) => options?.[name] ?? ""),
  }),
}));

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const mockInvoke = vi.mocked(invoke);
let latest = "0.4.0";
let hidden = false;

function updateChecks() {
  return mockInvoke.mock.calls.filter(([command]) => command === "check_for_update").length;
}

function toasts() {
  return useToastStore.getState().toasts.map((toast) => toast.title);
}

describe("automatic update check", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    profileLocalStorage.removeItem(LAST_UPDATE_CHECK_KEY);
    profileLocalStorage.removeItem(NOTIFIED_UPDATE_KEY);
    useToastStore.getState().clearToasts();
    useUIStore.setState({ autoCheckUpdates: true });
    latest = "0.4.0";
    hidden = false;
    Object.defineProperty(document, "hidden", { configurable: true, get: () => hidden });
    mockInvoke.mockReset();
    mockInvoke.mockImplementation((command) => {
      if (command === "check_for_update") {
        return Promise.resolve({
          current_version: "0.3.0",
          latest_version: latest,
          release_url: `https://github.com/QingJ01/Pebble/releases/tag/v${latest}`,
          is_newer: latest !== "0.3.0",
        });
      }
      return Promise.resolve(null);
    });
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("is due a day after the last check, but never right at start-up", () => {
    const now = 10 * UPDATE_CHECK_INTERVAL_MS;
    expect(nextCheckDelay(0, now)).toBe(UPDATE_CHECK_STARTUP_DELAY_MS);
    expect(nextCheckDelay(now - 1000, now)).toBe(UPDATE_CHECK_INTERVAL_MS - 1000);
    expect(nextCheckDelay(now - UPDATE_CHECK_INTERVAL_MS + 5, now)).toBe(UPDATE_CHECK_STARTUP_DELAY_MS);
    // A clock that moved backwards doesn't push the check out for days.
    expect(nextCheckDelay(now + 5 * UPDATE_CHECK_INTERVAL_MS, now)).toBe(UPDATE_CHECK_INTERVAL_MS);
  });

  it("checks after start-up, then daily, and tells about each new version once", async () => {
    renderHook(() => useAutoUpdateCheck());
    await act(() => vi.advanceTimersByTimeAsync(UPDATE_CHECK_STARTUP_DELAY_MS - 1));
    expect(updateChecks()).toBe(0);

    await act(() => vi.advanceTimersByTimeAsync(1));
    expect(updateChecks()).toBe(1);
    expect(toasts()).toEqual(["Pebble 0.4.0 is available"]);
    const toast = useToastStore.getState().toasts[0];
    expect(toast.message).toBe("You're on 0.3.0");
    expect(toast.image).toBeTruthy();
    toast.action!.onClick();
    expect(mockInvoke).toHaveBeenCalledWith("open_external_url", {
      url: "https://github.com/QingJ01/Pebble/releases/tag/v0.4.0",
    });
    expect(profileLocalStorage.getItem(LAST_UPDATE_CHECK_KEY)).not.toBeNull();

    // The next day: same version, no second notice.
    useToastStore.getState().clearToasts();
    await act(() => vi.advanceTimersByTimeAsync(UPDATE_CHECK_INTERVAL_MS));
    expect(updateChecks()).toBe(2);
    expect(toasts()).toEqual([]);

    // A newer one is announced.
    latest = "0.4.1";
    await act(() => vi.advanceTimersByTimeAsync(UPDATE_CHECK_INTERVAL_MS));
    expect(updateChecks()).toBe(3);
    expect(toasts()).toEqual(["Pebble 0.4.1 is available"]);
  });

  it("waits for the day to pass after a recent check", async () => {
    profileLocalStorage.setItem(LAST_UPDATE_CHECK_KEY, String(Date.now() - 2 * 60 * 60_000));
    renderHook(() => useAutoUpdateCheck());
    await act(() => vi.advanceTimersByTimeAsync(UPDATE_CHECK_INTERVAL_MS - 2 * 60 * 60_000 - 1000));
    expect(updateChecks()).toBe(0);
    await act(() => vi.advanceTimersByTimeAsync(1000));
    expect(updateChecks()).toBe(1);
  });

  it("does nothing when turned off, and stops when turned off", async () => {
    useUIStore.setState({ autoCheckUpdates: false });
    const { rerender } = renderHook(() => useAutoUpdateCheck());
    await act(() => vi.advanceTimersByTimeAsync(3 * UPDATE_CHECK_INTERVAL_MS));
    expect(updateChecks()).toBe(0);

    act(() => useUIStore.getState().setAutoCheckUpdates(true));
    rerender();
    await act(() => vi.advanceTimersByTimeAsync(UPDATE_CHECK_STARTUP_DELAY_MS));
    expect(updateChecks()).toBe(1);
    act(() => useUIStore.getState().setAutoCheckUpdates(false));
    rerender();
    await act(() => vi.advanceTimersByTimeAsync(3 * UPDATE_CHECK_INTERVAL_MS));
    expect(updateChecks()).toBe(1);
    expect(profileLocalStorage.getItem("pebble-auto-check-updates")).toBe("false");
  });

  it("tries again in an hour when GitHub can't be reached, without a notice", async () => {
    mockInvoke.mockImplementationOnce(() => Promise.reject("Couldn't reach GitHub"));
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    renderHook(() => useAutoUpdateCheck());
    await act(() => vi.advanceTimersByTimeAsync(UPDATE_CHECK_STARTUP_DELAY_MS));
    expect(updateChecks()).toBe(1);
    expect(toasts()).toEqual([]);
    expect(profileLocalStorage.getItem(LAST_UPDATE_CHECK_KEY)).toBeNull();

    await act(() => vi.advanceTimersByTimeAsync(UPDATE_CHECK_RETRY_MS));
    expect(updateChecks()).toBe(2);
    expect(toasts()).toEqual(["Pebble 0.4.0 is available"]);
    warn.mockRestore();
  });

  it("holds the notice while the window is hidden in the tray", async () => {
    hidden = true;
    renderHook(() => useAutoUpdateCheck());
    await act(() => vi.advanceTimersByTimeAsync(UPDATE_CHECK_STARTUP_DELAY_MS));
    expect(updateChecks()).toBe(1);
    expect(toasts()).toEqual([]);

    // Not marked as told yet: quitting from the tray now keeps it for later.
    expect(profileLocalStorage.getItem(NOTIFIED_UPDATE_KEY)).toBeNull();

    hidden = false;
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(toasts()).toEqual(["Pebble 0.4.0 is available"]);
    expect(profileLocalStorage.getItem(NOTIFIED_UPDATE_KEY)).toBe("0.4.0");
  });

  it("tells about a version held while hidden after a restart", async () => {
    hidden = true;
    const first = renderHook(() => useAutoUpdateCheck());
    await act(() => vi.advanceTimersByTimeAsync(UPDATE_CHECK_STARTUP_DELAY_MS));
    expect(toasts()).toEqual([]);
    // Pebble quits from the tray before the window was opened.
    first.unmount();

    hidden = false;
    profileLocalStorage.removeItem(LAST_UPDATE_CHECK_KEY);
    renderHook(() => useAutoUpdateCheck());
    await act(() => vi.advanceTimersByTimeAsync(UPDATE_CHECK_STARTUP_DELAY_MS));
    expect(toasts()).toEqual(["Pebble 0.4.0 is available"]);
  });

  it("shows only the newest of the versions found while hidden", async () => {
    hidden = true;
    renderHook(() => useAutoUpdateCheck());
    await act(() => vi.advanceTimersByTimeAsync(UPDATE_CHECK_STARTUP_DELAY_MS));
    latest = "0.4.1";
    await act(() => vi.advanceTimersByTimeAsync(UPDATE_CHECK_INTERVAL_MS));
    expect(updateChecks()).toBe(2);
    expect(toasts()).toEqual([]);

    hidden = false;
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(toasts()).toEqual(["Pebble 0.4.1 is available"]);
  });
});
