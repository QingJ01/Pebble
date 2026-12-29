import { fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: vi.fn() },
  useTranslation: () => ({ t: (key: string, fallback?: string) => fallback ?? key }),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn().mockResolvedValue([]) }));

import InboxView from "@/features/inbox/InboxView";
import { useUIStore } from "@/stores/ui.store";

describe("InboxView welcome screen", () => {
  beforeEach(() => {
    useUIStore.setState({ activeView: "inbox", settingsTab: "about" });
    render(
      <QueryClientProvider client={new QueryClient()}>
        <InboxView />
      </QueryClientProvider>,
    );
  });

  it.each([
    ["Add Account", "accounts"],
    ["Restore from backup", "cloudSync"],
  ])("%s opens the %s settings", (name, settingsTab) => {
    fireEvent.click(screen.getByRole("button", { name }));
    expect(useUIStore.getState()).toMatchObject({ activeView: "settings", settingsTab });
  });
});
