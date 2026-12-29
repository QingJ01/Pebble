import { useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import { loadAutoBackupConfig, type RemoteBackupInfo } from "@/lib/api";
import { useToastStore } from "@/stores/toast.store";
import { useUIStore } from "@/stores/ui.store";

const CONFLICT_TOAST_MS = 15_000;

/**
 * Says once per remote backup that automatic backup is on hold because the
 * server has another device's backup.
 */
export function useBackupConflictNotice() {
  const { t } = useTranslation();
  const tRef = useRef(t);
  tRef.current = t;
  const announced = useRef<number | null>(null);

  useEffect(() => {
    let stopped = false;

    const announce = (conflict: RemoteBackupInfo) => {
      if (stopped || announced.current === conflict.exported_at) return;
      announced.current = conflict.exported_at;
      const t = tRef.current;
      useToastStore.getState().addToast({
        type: "warning",
        message: t(
          "cloudSync.autoBackupOnHold",
          "Automatic backup is on hold: the server has a backup from another device.",
        ),
        duration: CONFLICT_TOAST_MS,
        action: {
          label: t("cloudSync.reviewConflict", "Review"),
          onClick: () => {
            const ui = useUIStore.getState();
            ui.setSettingsTab("cloudSync");
            ui.setActiveView("settings");
          },
        },
      });
    };

    const unlisten = listen<RemoteBackupInfo>("cloud-sync:auto-backup-conflict", (event) =>
      announce(event.payload),
    );
    // The first check can finish before this listener exists.
    loadAutoBackupConfig()
      .then((config) => {
        if (config?.enabled && config.conflict) announce(config.conflict);
      })
      .catch(() => {});

    return () => {
      stopped = true;
      void unlisten.then((fn) => fn());
    };
  }, []);
}
