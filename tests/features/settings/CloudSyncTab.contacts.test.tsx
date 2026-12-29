import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  previewWebdavBackup: vi.fn(),
  loadAutoBackupConfig: vi.fn(),
  invalidateQueries: vi.fn(),
  listeners: new Map<string, (event: { payload: unknown }) => void>(),
}));

vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: vi.fn() },
  useTranslation: () => ({
    t: (key: string, fallback?: string | Record<string, unknown>, options?: Record<string, unknown>) => {
      let value = typeof fallback === "string" ? fallback : key;
      const values = typeof fallback === "object" ? fallback : options;
      for (const [name, replacement] of Object.entries(values ?? {})) {
        value = value.replaceAll(`{{${name}}}`, String(replacement));
      }
      return value;
    },
  }),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: (name: string, handler: (event: { payload: unknown }) => void) => {
    mocks.listeners.set(name, handler);
    return Promise.resolve(() => {});
  },
}));

vi.mock("@tanstack/react-query", () => ({
  useQueryClient: () => ({ invalidateQueries: mocks.invalidateQueries }),
}));

vi.mock("@/lib/api", () => ({
  testWebdavConnection: vi.fn(),
  backupToWebdav: vi.fn(),
  exportBackupFile: vi.fn(),
  importBackupFile: vi.fn(),
  previewBackupFile: vi.fn(),
  previewWebdavBackup: (...args: unknown[]) => mocks.previewWebdavBackup(...args),
  restoreFromWebdav: vi.fn(),
  saveAutoBackupConfig: vi.fn(),
  loadAutoBackupConfig: () => mocks.loadAutoBackupConfig(),
  listAccounts: vi.fn(),
  startSync: vi.fn(),
}));

import CloudSyncTab from "@/features/settings/CloudSyncTab";
import {
  backupToWebdav,
  importBackupFile,
  listAccounts,
  previewBackupFile,
  restoreFromWebdav,
  startSync,
  type Account,
} from "@/lib/api";

describe("CloudSyncTab contact backups", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.loadAutoBackupConfig.mockResolvedValue(null);
    mocks.previewWebdavBackup.mockResolvedValue({
      version: 2,
      exported_at: 1_700_000_000,
      account_count: 1,
      rule_count: 2,
      kanban_card_count: 3,
      kanban_note_count: 4,
      contact_count: 7,
      has_translate_config: false,
      has_encrypted_secrets: false,
      secret_account_count: 0,
      has_translate_secret: false,
      size_bytes: 2048,
    });
  });

  it("shows the contact count in the restore preview", async () => {
    render(<CloudSyncTab />);

    fireEvent.click(screen.getByRole("button", { name: "Restore Settings Backup" }));

    expect(await screen.findByText(/Contacts: 7/)).toBeTruthy();
  });

  it("explains that existing OAuth connections are preserved after private restore", async () => {
    const preview = await mocks.previewWebdavBackup();
    mocks.previewWebdavBackup.mockResolvedValue({ ...preview, has_encrypted_secrets: true, secret_account_count: 1 });
    vi.mocked(restoreFromWebdav).mockResolvedValue("Restored");
    vi.mocked(listAccounts).mockResolvedValue([{ id: "restored" } as Account]);
    vi.mocked(startSync).mockResolvedValue("started");
    render(<CloudSyncTab />);
    fireEvent.change(screen.getByPlaceholderText("Required for backing up or restoring secrets"), { target: { value: "test-passphrase" } });
    fireEvent.click(screen.getByRole("button", { name: "Restore Settings Backup" }));
    const dialog = await screen.findByRole("dialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "Restore and overwrite" }));
    expect(await screen.findByText(/Existing OAuth connections and mailboxes with local data were preserved/)).toBeTruthy();
    await vi.waitFor(() => expect(startSync).toHaveBeenCalledWith("restored", expect.anything()));
  });

  it("asks before replacing another device's backup", async () => {
    vi.mocked(backupToWebdav)
      .mockResolvedValueOnce({ conflict: { exported_at: 1_700_000_000, account_count: 2 } })
      .mockResolvedValueOnce({ conflict: null });
    render(<CloudSyncTab />);

    fireEvent.click(screen.getByRole("button", { name: "Backup Settings" }));
    const dialog = await screen.findByRole("dialog");
    expect(backupToWebdav).toHaveBeenLastCalledWith("", "", "", undefined, false);
    expect(screen.queryByText("cloudSync.backupSuccess")).toBeNull();

    fireEvent.click(within(dialog).getByRole("button", { name: "Replace backup" }));
    expect(await screen.findByText("cloudSync.backupSuccess")).toBeTruthy();
    expect(backupToWebdav).toHaveBeenLastCalledWith("", "", "", undefined, true);
  });

  it("explains why automatic backup is on hold", async () => {
    mocks.loadAutoBackupConfig.mockResolvedValue({
      url: "https://dav.example.com",
      username: "user",
      has_password: true,
      has_secret_passphrase: false,
      secret_passphrase_is_weak: false,
      interval_minutes: 60,
      enabled: true,
      conflict: { exported_at: 1_700_000_000, account_count: 2 },
    });
    render(<CloudSyncTab />);
    expect(await screen.findByText("cloudSync.autoBackupConflict")).toBeTruthy();
  });

  it("shows and clears the hold while the page is open", async () => {
    render(<CloudSyncTab />);
    await screen.findByText("Automatic Backup");
    const emit = (name: string, payload?: unknown) => act(() => mocks.listeners.get(name)!({ payload }));

    emit("cloud-sync:auto-backup-conflict", { exported_at: 1_700_000_000, account_count: 2 });
    expect(screen.getByText("cloudSync.autoBackupConflict")).toBeTruthy();
    emit("cloud-sync:auto-backup-complete");
    expect(screen.queryByText("cloudSync.autoBackupConflict")).toBeNull();
  });

  it("continues a file import only once the password is typed in full", async () => {
    const preview = await mocks.previewWebdavBackup();
    vi.mocked(previewBackupFile).mockResolvedValue({ ...preview, has_encrypted_secrets: true });
    vi.mocked(importBackupFile).mockResolvedValue("Restored");
    vi.mocked(listAccounts).mockResolvedValue([]);
    const { container } = render(<CloudSyncTab />);
    const file = new File(["{}"], "backup.json");
    file.text = () => Promise.resolve("{}");
    fireEvent.change(container.querySelector("input[type=file]")!, { target: { files: [file] } });
    await screen.findByText(/Enter the backup encryption password before restoring/);

    const passphrase = screen.getByPlaceholderText("Required for backing up or restoring secrets");
    fireEvent.change(passphrase, { target: { value: "t" } });
    expect(screen.queryByRole("dialog")).toBeNull();
    fireEvent.change(passphrase, { target: { value: "test-passphrase" } });
    fireEvent.keyDown(passphrase, { key: "Enter" });
    const dialog = await screen.findByRole("dialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "Restore and overwrite" }));
    await vi.waitFor(() => expect(importBackupFile).toHaveBeenCalledWith("{}", "test-passphrase"));
  });
});
