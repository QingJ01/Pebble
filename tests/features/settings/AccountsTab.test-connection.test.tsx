import "@testing-library/jest-dom/vitest";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import AccountsTab from "../../../src/features/settings/AccountsTab";
import { testAccountConnection } from "../../../src/lib/api";

vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: vi.fn() },
  useTranslation: () => ({
    t: (_key: string, fallback?: string) => fallback ?? _key,
  }),
}));

vi.mock("@tanstack/react-query", () => ({
  useQueryClient: () => ({ invalidateQueries: vi.fn(() => Promise.resolve()) }),
}));

vi.mock("../../../src/hooks/queries", () => ({
  accountsQueryKey: ["accounts"],
  useAccountsQuery: () => ({
    data: [
      { id: "old", email: "old@example.com", display_name: "Old", provider: "imap", color: "#22c55e", created_at: 1, updated_at: 1 },
      { id: "new", email: "new@example.com", display_name: "New", provider: "imap", color: "#3b82f6", created_at: 1, updated_at: 1 },
    ],
  }),
}));

vi.mock("../../../src/lib/api", () => ({
  deleteAccount: vi.fn(),
  testAccountConnection: vi.fn(),
}));

vi.mock("../../../src/components/AccountSetup", () => ({ default: () => null }));

vi.mock("../../../src/stores/mail.store", () => ({
  useMailStore: { getState: () => ({ activeAccountId: null, setActiveAccountId: vi.fn() }) },
}));

vi.mock("../../../src/stores/ui.store", () => ({
  realtimePreferenceToPollInterval: () => 3,
  useUIStore: (selector: (state: { realtimeStatusByAccount: Record<string, unknown> }) => unknown) =>
    selector({ realtimeStatusByAccount: {} }),
}));

vi.mock("../../../src/stores/toast.store", () => ({
  useToastStore: { getState: () => ({ addToast: vi.fn() }) },
}));

describe("AccountsTab connection test", () => {
  it("shows the result under the account it was run for, explaining undecryptable credentials", async () => {
    const raw = "Saved credentials can't be decrypted on this device; ... (Authentication failed: Decryption failed: aead::Error)";
    vi.mocked(testAccountConnection).mockRejectedValueOnce({ kind: "Auth", message: raw });

    render(<AccountsTab />);
    fireEvent.click(screen.getAllByRole("button", { name: "Test Connection" })[0]);

    const notice = await waitFor(() => screen.getByText(/aead::Error/));
    expect(notice).toHaveTextContent("can't be decrypted on this device, usually because the key");
    const row = notice.closest(".settings-list__row");
    expect(row).toHaveTextContent("old@example.com");
    expect(row).not.toHaveTextContent("new@example.com");
  });
});
