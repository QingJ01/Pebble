import { useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import { profileLocalStorage } from "@/lib/profileStorage";
import { useToastStore } from "@/stores/toast.store";
import { useUIStore } from "@/stores/ui.store";
import { checkForUpdate, type UpdateInfo } from "@/features/updates/api";
import appIconUrl from "@/assets/app-icon.png";

/** When the last automatic check got an answer (ms since epoch). */
export const LAST_UPDATE_CHECK_KEY = "pebble-update-last-check";
/** The newest version Pebble has already told the user about. */
export const NOTIFIED_UPDATE_KEY = "pebble-update-notified-version";

export const UPDATE_CHECK_INTERVAL_MS = 24 * 60 * 60_000;
/** Mail sync goes first after a start. */
export const UPDATE_CHECK_STARTUP_DELAY_MS = 60_000;
/** After a failed check (offline, GitHub unreachable). */
export const UPDATE_CHECK_RETRY_MS = 60 * 60_000;
const UPDATE_TOAST_MS = 15_000;

/** When the next check is due: a day after the last one, but never right at
 *  start-up and never more than a day away (the clock may have moved). */
export function nextCheckDelay(lastCheck: number, now: number): number {
  const due = lastCheck + UPDATE_CHECK_INTERVAL_MS - now;
  return Math.min(UPDATE_CHECK_INTERVAL_MS, Math.max(UPDATE_CHECK_STARTUP_DELAY_MS, due));
}

/**
 * Checks GitHub for a new Pebble release once a day while the setting is on
 * (Settings → About), and says so once per new version.
 */
export function useAutoUpdateCheck() {
  const { t } = useTranslation();
  const enabled = useUIStore((s) => s.autoCheckUpdates);
  const tRef = useRef(t);
  tRef.current = t;

  useEffect(() => {
    if (!enabled) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let stopped = false;
    let waitForWindow: (() => void) | undefined;

    const schedule = (delay: number) => {
      timer = setTimeout(() => void run(), delay);
    };

    function announce({ latest_version: version, current_version: current, release_url: url }: UpdateInfo) {
      const show = () => {
        // Marked only once it is on screen: a notice held for a hidden
        // window is not lost if Pebble quits before the window comes back.
        profileLocalStorage.setItem(NOTIFIED_UPDATE_KEY, version);
        const t = tRef.current;
        useToastStore.getState().addToast({
          type: "info",
          image: appIconUrl,
          title: t("about.updateAvailable", "Pebble {{version}} is available", { version }),
          message: t("about.updateCurrentVersion", "You're on {{version}}", { version: current }),
          duration: UPDATE_TOAST_MS,
          action: {
            label: t("about.download", "Download"),
            onClick: () => {
              invoke("open_external_url", { url }).catch((err) => console.warn("Failed to open external URL", err));
            },
          },
        });
      };
      if (!document.hidden) {
        show();
        return;
      }
      // Hidden in the tray: say it once the window is back. A newer version
      // found meanwhile replaces the one waiting.
      if (waitForWindow) document.removeEventListener("visibilitychange", waitForWindow);
      waitForWindow = () => {
        if (document.hidden) return;
        document.removeEventListener("visibilitychange", waitForWindow!);
        waitForWindow = undefined;
        show();
      };
      document.addEventListener("visibilitychange", waitForWindow);
    }

    async function run() {
      try {
        const info = await checkForUpdate();
        if (stopped) return;
        profileLocalStorage.setItem(LAST_UPDATE_CHECK_KEY, String(Date.now()));
        if (info.is_newer && profileLocalStorage.getItem(NOTIFIED_UPDATE_KEY) !== info.latest_version) {
          announce(info);
        }
        schedule(UPDATE_CHECK_INTERVAL_MS);
      } catch (error) {
        if (stopped) return;
        console.warn("Automatic update check failed", error);
        schedule(UPDATE_CHECK_RETRY_MS);
      }
    }

    const lastCheck = Number(profileLocalStorage.getItem(LAST_UPDATE_CHECK_KEY)) || 0;
    schedule(nextCheckDelay(lastCheck, Date.now()));
    return () => {
      stopped = true;
      clearTimeout(timer);
      if (waitForWindow) document.removeEventListener("visibilitychange", waitForWindow);
    };
  }, [enabled]);
}
