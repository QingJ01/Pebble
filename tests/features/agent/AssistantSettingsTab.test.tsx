import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import AssistantSettingsTab from "../../../src/features/agent/AssistantSettingsTab";

vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: vi.fn() },
  useTranslation: () => ({
    t: (_key: string, fallback?: string, vars?: Record<string, unknown>) =>
      (fallback ?? _key).replace(/\{\{(\w+)\}\}/g, (_, name) => String(vars?.[name] ?? "")),
  }),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const mockInvoke = vi.mocked(invoke);

const connections = [
  {
    id: "c-openai", name: "OpenAI", kind: "openai_compatible", endpoint: "https://api.openai.com",
    hasApiKey: true, local: false, usedBy: ["assistant"], chatgpt: null,
  },
  {
    id: "c-ollama", name: "Ollama", kind: "openai_compatible", endpoint: "http://localhost:11434",
    hasApiKey: false, local: true, usedBy: [], chatgpt: null,
  },
  {
    id: "chatgpt", name: "ChatGPT", kind: "chatgpt", endpoint: "", hasApiKey: false, local: false, usedBy: [],
    chatgpt: { signedIn: true, email: "me@example.com", planUse: true },
  },
];

function wrap() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <AssistantSettingsTab />
    </QueryClientProvider>,
  );
}

describe("AssistantSettingsTab", () => {
  beforeEach(() => {
    mockInvoke.mockReset();
    mockInvoke.mockImplementation((command, args) => {
      switch (command) {
        case "get_agent_model":
          return Promise.resolve({
            configured: true, connectionId: "c-openai", connectionName: "OpenAI", endpoint: "https://api.openai.com",
            model: "gpt-4o-mini", hasApiKey: true, local: false, chatgpt: false, background: true,
          });
        case "get_model_connections":
          return Promise.resolve({ connections, chatgptWelcomePending: false });
        case "list_connection_models":
          return Promise.resolve((args as { id: string }).id === "c-ollama" ? [{ id: "qwen2.5:7b", label: "qwen2.5:7b" }] : []);
        case "set_agent_model":
          return Promise.resolve({ configured: true, ...(args as object) });
        case "test_agent_model":
          return Promise.resolve({ ok: true, latencyMs: 321, message: "" });
        default:
          return Promise.resolve(null);
      }
    });
  });

  it("picks a model on a shared connection, tests and saves it", async () => {
    wrap();
    const connection = (await screen.findByLabelText("Connection")) as HTMLSelectElement;
    await waitFor(() => expect(connection.value).toBe("c-openai"));
    expect((screen.getByLabelText("Model") as HTMLInputElement).value).toBe("gpt-4o-mini");
    expect(screen.queryByLabelText("API key")).toBeNull();

    fireEvent.change(connection, { target: { value: "c-ollama" } });
    fireEvent.change(screen.getByLabelText("Model"), { target: { value: "qwen2.5:7b" } });
    await waitFor(() => expect(mockInvoke).toHaveBeenCalledWith("list_connection_models", { id: "c-ollama" }));

    fireEvent.click(screen.getByRole("button", { name: "Test connection" }));
    expect(await screen.findByText("Connected · answered in 321 ms")).toBeTruthy();
    expect(mockInvoke).toHaveBeenCalledWith("test_agent_model", { connectionId: "c-ollama", model: "qwen2.5:7b" });

    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("set_agent_model", { connectionId: "c-ollama", model: "qwen2.5:7b" }),
    );
    expect(await screen.findByText(/This model runs on your computer/)).toBeTruthy();
  });

  it("warns that cloud models receive the mail you ask about", async () => {
    wrap();
    expect(await screen.findByText(/the mail it needs to answer is sent to this service/)).toBeTruthy();
  });

  it("says the ChatGPT plan is used only for what you ask", async () => {
    wrap();
    const connection = (await screen.findByLabelText("Connection")) as HTMLSelectElement;
    await waitFor(() => expect(connection.value).toBe("c-openai"));
    fireEvent.change(connection, { target: { value: "chatgpt" } });
    expect(screen.getByText("Using ChatGPT plan")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Manage usage" })).toBeTruthy();
    expect(screen.getByText(/doesn't use your ChatGPT plan; it needs another connection/)).toBeTruthy();
    expect(screen.getByText(/sent to OpenAI under your ChatGPT plan/)).toBeTruthy();
  });
});
