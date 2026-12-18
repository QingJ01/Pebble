import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import TranslateTab from "../../../src/features/settings/TranslateTab";
import { getTranslateConfig, saveTranslateConfig } from "../../../src/lib/api";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, fallback?: string) => {
      const labels: Record<string, string> = {
        "translate.apiKey": "API Key",
        "translate.savedApiKeyPlaceholder": "Saved — leave blank to keep",
        "translate.mode": "API mode",
        "common.save": "Save",
      };
      return labels[key] ?? (typeof fallback === "string" ? fallback : key);
    },
  }),
}));

vi.mock("@/stores/toast.store", () => ({
  useToastStore: { getState: () => ({ addToast: vi.fn() }) },
}));

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

vi.mock("../../../src/lib/api", () => ({
  getTranslateConfig: vi.fn(),
  saveTranslateConfig: vi.fn(),
  testTranslateConnection: vi.fn(),
}));

const connections = [
  {
    id: "c-openai", name: "OpenAI", kind: "openai_compatible", endpoint: "https://api.openai.com",
    hasApiKey: true, local: false, usedBy: ["translate"], chatgpt: null,
  },
  {
    id: "chatgpt", name: "ChatGPT", kind: "chatgpt", endpoint: "", hasApiKey: false, local: false, usedBy: [],
    chatgpt: { signedIn: true, email: "me@example.com", planUse: true },
  },
];

function config(json: Record<string, unknown>) {
  return { id: "active", provider_type: json.type as string, config: JSON.stringify(json), is_enabled: true, created_at: 1, updated_at: 1 };
}

function wrap(client = new QueryClient({ defaultOptions: { queries: { retry: false } } })) {
  return render(
    <QueryClientProvider client={client}>
      <TranslateTab />
    </QueryClientProvider>,
  );
}

describe("TranslateTab", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(invoke).mockImplementation((command) => {
      if (command === "get_model_connections") return Promise.resolve({ connections, chatgptWelcomePending: false });
      if (command === "list_connection_models") return Promise.resolve([]);
      return Promise.resolve(null);
    });
    vi.mocked(saveTranslateConfig).mockResolvedValue(undefined);
  });

  it("shows a saved-key placeholder and saves a blank key to keep it", async () => {
    vi.mocked(getTranslateConfig).mockResolvedValue(config({ type: "deepl", api_key: "", has_api_key: true, use_free_api: true }));
    wrap();

    const apiKey = (await screen.findByLabelText("API Key")) as HTMLInputElement;
    await waitFor(() => expect(apiKey.placeholder).toBe("Saved — leave blank to keep"));
    expect(apiKey.value).toBe("");

    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() => expect(saveTranslateConfig).toHaveBeenCalledTimes(1));
    const [provider, saved] = vi.mocked(saveTranslateConfig).mock.calls[0];
    expect(provider).toBe("deepl");
    expect(JSON.parse(saved)).toMatchObject({ type: "deepl", api_key: "" });
  });

  it("translates with a model on a shared connection instead of its own key (#156)", async () => {
    vi.mocked(getTranslateConfig).mockResolvedValue(
      config({ type: "llm", endpoint: "", api_key: "", connection_id: "c-openai", model: "gpt-4o-mini", mode: "completions" }),
    );
    wrap();

    const connection = (await screen.findByLabelText("Connection")) as HTMLSelectElement;
    await waitFor(() => expect(connection.value).toBe("c-openai"));
    expect(screen.queryByLabelText("API Key")).toBeNull();
    expect(screen.getByLabelText("API mode")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(saveTranslateConfig).toHaveBeenCalledTimes(1));
    const [provider, saved] = vi.mocked(saveTranslateConfig).mock.calls[0];
    expect(provider).toBe("llm");
    expect(JSON.parse(saved)).toEqual({ type: "llm", connection_id: "c-openai", model: "gpt-4o-mini", mode: "completions" });
    // The connection list learns that translation now uses this connection.
    await waitFor(() =>
      expect(vi.mocked(invoke).mock.calls.filter(([command]) => command === "get_model_connections")).toHaveLength(2),
    );
  });

  it("can translate on the ChatGPT plan, with no API mode to choose (#155)", async () => {
    vi.mocked(getTranslateConfig).mockResolvedValue(
      config({ type: "llm", connection_id: "chatgpt", model: "gpt-5", mode: "completions" }),
    );
    wrap();

    const connection = (await screen.findByLabelText("Connection")) as HTMLSelectElement;
    await waitFor(() => expect(connection.value).toBe("chatgpt"));
    expect(screen.getByRole("option", { name: "ChatGPT plan" })).toBeTruthy();
    expect(screen.queryByLabelText("API mode")).toBeNull();
    expect(screen.getByText("Using ChatGPT plan")).toBeTruthy();
  });

  it("resets when its connection is removed, and keeps edits on an unchanged refetch (#156)", async () => {
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    vi.mocked(getTranslateConfig).mockResolvedValue(
      config({ type: "llm", connection_id: "c-openai", model: "gpt-4o-mini", mode: "completions" }),
    );
    wrap(client);
    const model = (await screen.findByDisplayValue("gpt-4o-mini")) as HTMLInputElement;
    const enabled = screen.getByLabelText("translate.enableTranslation") as HTMLInputElement;
    expect(enabled.checked).toBe(true);

    // Reloading the same stored config keeps what the user is typing.
    fireEvent.change(model, { target: { value: "gpt-4.1-mini" } });
    await act(() => client.invalidateQueries({ queryKey: ["translate", "config"] }));
    expect(vi.mocked(getTranslateConfig)).toHaveBeenCalledTimes(2);
    expect(model.value).toBe("gpt-4.1-mini");

    // Removing the connection deleted the config: the form starts over.
    vi.mocked(getTranslateConfig).mockResolvedValue(null);
    await act(() => client.invalidateQueries({ queryKey: ["translate", "config"] }));
    await waitFor(() => expect((screen.getByLabelText("translate.provider") as HTMLSelectElement).value).toBe("deeplx"));
    expect((screen.getByLabelText("translate.enableTranslation") as HTMLInputElement).checked).toBe(false);
    expect(screen.queryByLabelText("Connection")).toBeNull();
  });
});
