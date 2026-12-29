import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import MessageDetail from "../../src/components/MessageDetail";
import ThreadMessageBubble from "../../src/components/ThreadMessageBubble";
import { clearMessageCache } from "../../src/hooks/useMessageLoader";
import { fetchMessageBody, getMessage, getMessageWithHtml, getRenderedHtml, translateText } from "../../src/lib/api";
import type { Message } from "../../src/lib/api";
import { queryClient } from "../../src/lib/query-client";
import { useComposeStore } from "../../src/stores/compose.store";
import { useToastStore } from "../../src/stores/toast.store";
import { useUIStore } from "../../src/stores/ui.store";

const events = vi.hoisted(() => ({ mailNew: null as null | ((event: { payload: unknown }) => void) }));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((name: string, handler: (event: { payload: unknown }) => void) => {
    if (name === "mail:new") events.mailNew = handler;
    return Promise.resolve(() => { events.mailNew = null; });
  }),
}));
vi.mock("../../src/lib/api", () => ({
  trustSender: vi.fn(),
  fetchMessageBody: vi.fn(),
  getMessage: vi.fn(),
  getMessageWithHtml: vi.fn(),
  getRenderedHtml: vi.fn(),
  translateText: vi.fn(),
}));
vi.mock("../../src/hooks/mutations/useUpdateFlagsMutation", () => ({
  useUpdateFlagsMutation: () => ({ mutate: vi.fn() }),
}));
vi.mock("../../src/features/agent/FollowUpButton", () => ({ default: () => null }));
vi.mock("../../src/features/agent/AskPebbleButton", () => ({ default: () => null }));
vi.mock("../../src/features/notify/SenderNotifyAction", () => ({ default: () => null }));
vi.mock("../../src/components/MessageActionToolbar", () => ({ default: () => null }));
vi.mock("../../src/components/MoveToButton", () => ({ default: () => null }));
vi.mock("../../src/components/ContactAddressAction", () => ({ default: () => null }));
vi.mock("../../src/components/MessageParticipants", () => ({ default: () => null }));
vi.mock("../../src/components/AttachmentList", () => ({ default: () => <div>attachments</div> }));
vi.mock("../../src/components/ShadowDomEmail", () => ({
  ShadowDomEmail: ({ html }: { html: string }) => <div data-testid="body">{html}</div>,
}));

const listed = {
  id: "m1",
  account_id: "account-1",
  thread_id: "t1",
  subject: "Report",
  from_address: "a@example.com",
  from_name: "A",
  to_list: [],
  cc_list: [],
  bcc_list: [],
  has_attachments: false,
  body_state: "header_only",
  is_read: true,
  is_starred: false,
  is_draft: false,
  date: 1_700_000_000,
  body_text: "",
  body_html_raw: "",
} as unknown as Message;
const complete = {
  ...listed, body_state: "complete", body_text: "The figures", body_html_raw: "<p>The figures</p>", has_attachments: true,
} as Message;
const rendered = (html: string) => ({ html, trackers_blocked: [], images_blocked: 0 });

/** What the store holds; the backend's reads follow it. */
let stored: Message;
let downloads: Array<{ resolve: () => void; reject: (error: unknown) => void }>;

/** The loading text can be on screen before the effect that starts the download has run. */
async function startedDownload(index: number) {
  await waitFor(() => expect(downloads.length).toBeGreaterThan(index));
  return downloads[index];
}

async function finishDownload(index: number) {
  const download = await startedDownload(index);
  await act(async () => {
    stored = complete;
    download.resolve();
  });
}

async function failDownload(index: number) {
  const download = await startedDownload(index);
  await act(async () => { download.reject({ kind: "Network", message: "offline" }); });
}

beforeEach(() => {
  vi.clearAllMocks();
  clearMessageCache();
  stored = listed;
  downloads = [];
  vi.mocked(fetchMessageBody).mockImplementation(
    () => new Promise((resolve, reject) => { downloads.push({ resolve, reject }); }),
  );
  vi.mocked(getMessage).mockImplementation(async () => stored);
  vi.mocked(getMessageWithHtml).mockImplementation(async () => [stored, rendered(stored.body_html_raw)]);
  vi.mocked(getRenderedHtml).mockImplementation(async () => rendered(stored.body_html_raw));
  useToastStore.setState({ toasts: [] });
  useUIStore.setState({ activeView: "inbox" });
  useComposeStore.setState({ composeMode: null, composeReplyTo: null });
});

const renderReader = () => render(<MessageDetail messageId="m1" onBack={vi.fn()} />);

describe("a message without its content", () => {
  it("is downloaded when opened, and shown when it arrives", async () => {
    renderReader();
    expect(await screen.findByText("Downloading message…")).toBeTruthy();
    expect(await screen.findByText("Report")).toBeTruthy();
    expect(screen.queryByText("attachments")).toBeNull();
    await startedDownload(0);
    expect(fetchMessageBody).toHaveBeenCalledExactlyOnceWith("m1");

    await finishDownload(0);
    expect((await screen.findByTestId("body")).textContent).toContain("The figures");
    expect(screen.getByText("attachments")).toBeTruthy();
    expect(screen.queryByText("Downloading message…")).toBeNull();
  });

  it("cannot be translated", async () => {
    renderReader();
    await screen.findByText("Downloading message…");
    act(() => { document.dispatchEvent(new Event("pebble:toggle-bilingual")); });
    expect(translateText).not.toHaveBeenCalled();
  });

  it("says that it could not be downloaded, and tries again on request", async () => {
    renderReader();
    await screen.findByText("Downloading message…");
    await failDownload(0);
    expect((await screen.findByRole("alert")).textContent).toContain("couldn't be downloaded");

    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("Downloading message…")).toBeTruthy();
    await finishDownload(1);
    expect(await screen.findByTestId("body")).toBeTruthy();
  });

  it("appears after a failure when the background download brings it", async () => {
    renderReader();
    await screen.findByText("Downloading message…");
    await failDownload(0);
    await screen.findByRole("alert");
    await waitFor(() => expect(events.mailNew).not.toBeNull());
    stored = complete;
    await act(async () => { events.mailNew?.({ payload: { message_ids: ["m1"] } }); });
    expect(await screen.findByTestId("body")).toBeTruthy();
  });

  it("is downloaded in a thread only when it is expanded", async () => {
    const invalidate = vi.spyOn(queryClient, "invalidateQueries");
    const bubble = (message: Message) => <ThreadMessageBubble message={message} />;
    const view = render(bubble(listed));
    expect(fetchMessageBody).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { expanded: false }));
    expect(await screen.findByText("Downloading message…")).toBeTruthy();
    expect(getRenderedHtml).not.toHaveBeenCalled();

    await finishDownload(0);
    expect(invalidate).toHaveBeenCalledWith({ queryKey: ["threadMessages"] });
    view.rerender(bubble(complete));
    expect((await screen.findByTestId("body")).textContent).toContain("The figures");
  });
});

describe("replying to a message without its content", () => {
  it("waits for the content, so that nothing empty is quoted", async () => {
    useComposeStore.getState().openCompose("reply", listed);
    expect(useComposeStore.getState().composeMode).toBeNull();
    await finishDownload(0);
    await waitFor(() => expect(useComposeStore.getState().composeMode).toBe("reply"));
    expect(useComposeStore.getState().composeReplyTo?.body_text).toBe("The figures");
  });

  it("reports a failure instead of opening the composer", async () => {
    useComposeStore.getState().openCompose("forward", listed);
    await failDownload(0);
    await waitFor(() => expect(useToastStore.getState().toasts.some((toast) => toast.type === "error")).toBe(true));
    expect(useComposeStore.getState().composeMode).toBeNull();
  });

  it("does not open the composer after the user went elsewhere", async () => {
    useComposeStore.getState().openCompose("reply", listed);
    useUIStore.setState({ activeView: "settings" });
    await finishDownload(0);
    await waitFor(() => expect(getMessage).toHaveBeenCalled());
    await act(async () => {});
    expect(useComposeStore.getState().composeMode).toBeNull();
    expect(useUIStore.getState().activeView).toBe("settings");
  });
});
