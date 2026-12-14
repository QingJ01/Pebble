import { render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import AskPebbleButton from "../../../src/features/agent/AskPebbleButton";

vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: vi.fn() },
  useTranslation: () => ({ t: (_key: string, fallback?: string) => fallback ?? _key }),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

vi.mocked(invoke).mockImplementation((command) =>
  Promise.resolve(
    command === "list_accounts"
      ? [
        { id: "work", email: "me@work.example", provider: "imap" },
        { id: "gm", email: "me@gmail.com", provider: "gmail" },
      ]
      : null,
  ));

function show(accountId: string) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <AskPebbleButton accountId={accountId} messageId="m1" subject="Hi" from="Dana" />
    </QueryClientProvider>,
  );
}

describe("AskPebbleButton", () => {
  it("is offered for mail the assistant may read", async () => {
    show("work");
    expect(await screen.findByRole("button", { name: "Ask Pebble about this" })).toBeTruthy();
  });

  it("is hidden until the accounts are known", async () => {
    const base = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation((command, args) =>
      command === "list_accounts" ? new Promise(() => {}) : base(command, args));
    show("gm");
    await vi.waitFor(() => expect(vi.mocked(invoke)).toHaveBeenCalledWith("list_accounts"));
    expect(screen.queryByRole("button", { name: "Ask Pebble about this" })).toBeNull();
    vi.mocked(invoke).mockImplementation(base);
  });

  it("is hidden for Gmail mail", async () => {
    show("gm");
    await vi.waitFor(() => expect(vi.mocked(invoke)).toHaveBeenCalledWith("list_accounts"));
    await vi.waitFor(() => expect(screen.queryByRole("button", { name: "Ask Pebble about this" })).toBeNull());
  });
});
