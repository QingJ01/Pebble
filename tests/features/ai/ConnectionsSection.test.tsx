import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import ConnectionsSection from "../../../src/features/ai/ConnectionsSection";

vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: vi.fn() },
  useTranslation: () => ({
    t: (_key: string, fallback?: string, vars?: Record<string, unknown>) =>
      (fallback ?? _key).replace(/\{\{(\w+)\}\}/g, (_, name) => String(vars?.[name] ?? "")),
  }),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const mockInvoke = vi.mocked(invoke);

type View = { connections: Array<Record<string, unknown>>; chatgptWelcomePending: boolean };

const shared = {
  id: "c-openai", name: "OpenAI", kind: "openai_compatible", endpoint: "https://api.openai.com",
  hasApiKey: true, local: false, usedBy: ["assistant", "translate"], chatgpt: null,
};
const chatgpt = {
  id: "chatgpt", name: "ChatGPT", kind: "chatgpt", endpoint: "", hasApiKey: false, local: false, usedBy: ["translate"],
  chatgpt: { signedIn: true, email: "me@example.com", planUse: true },
};

let view: View;

function wrap() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <ConnectionsSection />
    </QueryClientProvider>,
  );
}

describe("Model connections (#156, #155)", () => {
  beforeEach(() => {
    view = { connections: [shared], chatgptWelcomePending: false };
    mockInvoke.mockReset();
    mockInvoke.mockImplementation((command, args) => {
      switch (command) {
        case "get_model_connections":
          return Promise.resolve(view);
        case "remove_model_connection":
        case "chatgpt_sign_out":
          view = { ...view, connections: view.connections.filter((c) => c.id !== (args as { id?: string })?.id) };
          return Promise.resolve(null);
        case "save_model_connection":
          return Promise.resolve({ ...shared, id: "c-new", ...(args as object) });
        case "chatgpt_sign_in":
          return new Promise(() => {});
        default:
          return Promise.resolve(null);
      }
    });
  });

  it("lists who uses a connection and names them before removing it", async () => {
    wrap();
    const row = (await screen.findByText("OpenAI")).closest(".settings-list__row") as HTMLElement;
    expect(within(row).getByText("Assistant")).toBeTruthy();
    expect(within(row).getByText("Translation")).toBeTruthy();
    expect(within(row).queryByText(/sk-/)).toBeNull();

    fireEvent.click(within(row).getByRole("button", { name: "Remove" }));
    const dialog = await screen.findByRole("alertdialog");
    expect(within(dialog).getByText(/Assistant, Translation use this connection and will stop/)).toBeTruthy();
    expect(within(dialog).getByText(/won't switch to another service by itself/)).toBeTruthy();

    fireEvent.click(within(dialog).getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(mockInvoke).toHaveBeenCalledWith("remove_model_connection", { id: "c-openai" }));
  });

  it("adds an API service once, without echoing its key", async () => {
    wrap();
    fireEvent.click(await screen.findByRole("button", { name: "Add an API service" }));
    fireEvent.click(screen.getByRole("button", { name: "DeepSeek" }));
    expect((screen.getByLabelText("Name") as HTMLInputElement).value).toBe("DeepSeek");
    fireEvent.change(screen.getByLabelText("API key"), { target: { value: "sk-new" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("save_model_connection", {
        id: null, name: "DeepSeek", endpoint: "https://api.deepseek.com", apiKey: "sk-new", clearApiKey: null,
      }),
    );
  });

  it("offers Continue with ChatGPT and shows it is waiting on the browser", async () => {
    wrap();
    fireEvent.click(await screen.findByRole("button", { name: "Continue with ChatGPT" }));
    expect(await screen.findByText("Finish signing in in your browser…")).toBeTruthy();
    expect(mockInvoke).toHaveBeenCalledWith("chatgpt_sign_in", { newAccount: false });
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(mockInvoke).toHaveBeenCalledWith("chatgpt_cancel_sign_in"));
  });

  it("shows the signed-in plan with Manage usage, and a one-time notice", async () => {
    view = { connections: [shared, chatgpt], chatgptWelcomePending: true };
    wrap();
    const row = (await screen.findByText("ChatGPT plan · me@example.com")).closest(".settings-list__row") as HTMLElement;
    expect(within(row).getByText("Using ChatGPT plan")).toBeTruthy();
    expect(within(row).getByRole("button", { name: "Manage usage" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Continue with ChatGPT" })).toBeNull();

    const welcome = await screen.findByRole("dialog");
    expect(within(welcome).getByText("You're using your ChatGPT plan")).toBeTruthy();
    fireEvent.click(within(welcome).getByRole("button", { name: "Got it" }));
    await waitFor(() => expect(mockInvoke).toHaveBeenCalledWith("chatgpt_ack_welcome"));

    fireEvent.click(within(row).getByRole("button", { name: "Disconnect" }));
    const confirm = await screen.findByRole("alertdialog");
    expect(within(confirm).getByText(/revokes its access/)).toBeTruthy();
    fireEvent.click(within(confirm).getByRole("button", { name: "Disconnect" }));
    await waitFor(() => expect(mockInvoke).toHaveBeenCalledWith("remove_model_connection", { id: "chatgpt" }));
  });
});
