import { render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import AgentView from "../../../src/features/agent/AgentView";
import { storedCardSummary, summaryLanguage, type AgentEvent } from "../../../src/features/agent/api";

vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: vi.fn() },
  useTranslation: () => ({
    i18n: { language: "zh-CN" },
    t: (_key: string, fallback?: string | Record<string, unknown>, vars?: Record<string, unknown>) => {
      const options = typeof fallback === "object" ? fallback : vars;
      const text = typeof fallback === "string" ? fallback : String(options?.defaultValue ?? _key);
      return text.replace(/\{\{(\w+)\}\}/g, (_, name) => String(options?.[name] ?? ""));
    },
  }),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => {})) }));

const mockInvoke = vi.mocked(invoke);
const NOW = Math.floor(Date.now() / 1000);
const SNIPPET = "Hi, could you send me the Q3 report by Friday? Thanks.";

function awaiting(payload: Record<string, unknown> = {}): AgentEvent {
  return {
    id: "e1", kind: "awaiting_reply", dedupeKey: "awaiting:m1", accountId: "a1", messageId: "m1", threadId: null,
    watchId: null, conversationId: null, createdAt: NOW - 600, readAt: null, dismissedAt: null,
    pushState: "in_app", pushedAt: null, resolution: null,
    payload: { from: "Alice", fromAddress: "alice@example.test", subject: "Q3 report", snippet: SNIPPET, receivedAt: NOW - 90_000, ...payload },
  };
}

function setup(events: AgentEvent[], { cardSummary, configured }: { cardSummary: boolean; configured: boolean }) {
  mockInvoke.mockReset();
  mockInvoke.mockImplementation((command) => {
    switch (command) {
      case "list_agent_events": return Promise.resolve(events);
      case "list_thread_watches":
      case "agent_chat_list":
      case "agent_chat_running":
      case "list_accounts":
      case "list_digest":
        return Promise.resolve([]);
      case "get_agent_model":
        return Promise.resolve({ configured, endpoint: "http://127.0.0.1:11434", model: "m", hasApiKey: false, local: true, connectionId: "c1", connectionName: "Ollama", chatgpt: false, background: configured });
      case "get_notify_settings":
        return Promise.resolve({ defaults: { cardSummary }, accounts: {} });
      case "summarize_agent_card": return Promise.resolve("Alice 想在周五前拿到 Q3 报告。");
      default: return Promise.resolve(null);
    }
  });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(<QueryClientProvider client={client}><AgentView /></QueryClientProvider>);
}

const summarizeCalls = () => mockInvoke.mock.calls.filter(([command]) => command === "summarize_agent_card");

describe("AI summaries on assistant mail cards", () => {
  beforeEach(() => mockInvoke.mockReset());

  it("keeps the snippet and asks no model while the setting is off", async () => {
    setup([awaiting()], { cardSummary: false, configured: true });
    expect(await screen.findByText(SNIPPET)).toBeTruthy();
    await waitFor(() => expect(mockInvoke).toHaveBeenCalledWith("get_notify_settings"));
    expect(summarizeCalls()).toHaveLength(0);
  });

  it("keeps the snippet without a model even when the setting is on", async () => {
    setup([awaiting()], { cardSummary: true, configured: false });
    expect(await screen.findByText(SNIPPET)).toBeTruthy();
    await waitFor(() => expect(mockInvoke).toHaveBeenCalledWith("get_agent_model"));
    expect(summarizeCalls()).toHaveLength(0);
  });

  it("shows a summary in the app's language in place of the snippet", async () => {
    setup([awaiting()], { cardSummary: true, configured: true });
    const summary = await screen.findByText("Alice 想在周五前拿到 Q3 报告。");
    expect(summary.classList.contains("agent-ai-text")).toBe(false);
    expect(summary.getAttribute("title")).toBe(SNIPPET);
    expect(screen.queryByText(SNIPPET)).toBeNull();
    expect(summarizeCalls()).toEqual([["summarize_agent_card", { eventId: "e1", language: "zh" }]]);
  });

  it("uses a summary stored for this language without asking again", async () => {
    setup([awaiting({ cardSummary: { lang: "zh", text: "已存的中文概要" } })], { cardSummary: true, configured: true });
    expect(await screen.findByText("已存的中文概要")).toBeTruthy();
    expect(summarizeCalls()).toHaveLength(0);
  });
});

describe("stored summaries", () => {
  it("are kept per language", () => {
    expect(summaryLanguage("zh-CN")).toBe("zh");
    expect(summaryLanguage("en-US")).toBe("en");
    const stored = awaiting({ cardSummary: { lang: "en", text: "Alice wants the Q3 report." } });
    expect(storedCardSummary(stored, "en")).toBe("Alice wants the Q3 report.");
    expect(storedCardSummary(stored, "zh-CN")).toBeNull();
    expect(storedCardSummary(awaiting(), "en")).toBeNull();
  });
});
