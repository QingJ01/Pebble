import { renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  handler: undefined as ((event: { payload: unknown }) => void) | undefined,
  loadAutoBackupConfig: vi.fn(),
}));

vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: vi.fn() },
  useTranslation: () => ({ t: (_key: string, fallback: string) => fallback }),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((_name: string, handler: (event: { payload: unknown }) => void) => {
    mocks.handler = handler;
    return Promise.resolve(vi.fn());
  }),
}));
vi.mock("@/lib/api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api")>()),
  loadAutoBackupConfig: () => mocks.loadAutoBackupConfig(),
}));

import { useBackupConflictNotice } from "@/app/useBackupConflictNotice";
import { useToastStore } from "@/stores/toast.store";
import { useUIStore } from "@/stores/ui.store";

describe("useBackupConflictNotice", () => {
  const addToast = vi.fn();

  beforeEach(() => {
    vi.clearAllMocks();
    useToastStore.setState({ addToast });
  });

  it("announces a conflict found before start-up once and opens the backup page", async () => {
    const conflict = { exported_at: 10, account_count: 2 };
    mocks.loadAutoBackupConfig.mockResolvedValue({ enabled: true, conflict });
    renderHook(() => useBackupConflictNotice());

    await waitFor(() => expect(addToast).toHaveBeenCalledTimes(1));
    mocks.handler?.({ payload: conflict });
    expect(addToast).toHaveBeenCalledTimes(1);
    mocks.handler?.({ payload: { ...conflict, exported_at: 20 } });
    expect(addToast).toHaveBeenCalledTimes(2);

    addToast.mock.calls[0][0].action.onClick();
    expect(useUIStore.getState()).toMatchObject({ activeView: "settings", settingsTab: "cloudSync" });
  });

  it("stays quiet while automatic backup is off", async () => {
    mocks.loadAutoBackupConfig.mockResolvedValue({
      enabled: false,
      conflict: { exported_at: 10, account_count: 2 },
    });
    renderHook(() => useBackupConflictNotice());
    await Promise.resolve();
    await Promise.resolve();
    expect(addToast).not.toHaveBeenCalled();
  });
});
