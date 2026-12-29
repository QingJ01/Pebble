import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor } from "@testing-library/react";
import type { ReactElement } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import KanbanCard from "@/features/kanban/KanbanCard";
import SearchResultItem from "@/features/search/SearchResultItem";
import MessageItem from "@/components/MessageItem";
import MessageParticipants from "@/components/MessageParticipants";
import ThreadItem from "@/components/ThreadItem";
import ThreadMessageBubble from "@/components/ThreadMessageBubble";
import { ContactNamesProvider } from "@/hooks/useContactNames";
import { contactsQueryRoot } from "@/hooks/queries/useContactsQuery";
import { listContactNames, type Message, type SearchHit, type ThreadSummary } from "@/lib/api";

vi.mock("@/lib/api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api")>()),
  listContactNames: vi.fn(),
}));
vi.mock("@/components/ContactAddressAction", () => ({ default: () => null }));
vi.mock("@/hooks/queries/useKanbanCardsQuery", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/hooks/queries/useKanbanCardsQuery")>()),
  useIsInKanban: () => false,
}));
vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => {} },
  useTranslation: () => ({
    t: (key: string, fallback?: unknown, values?: Record<string, string>) =>
      (typeof fallback === "string" ? fallback : key)
        .replace(/\{\{(\w+)\}\}/g, (_match, name) => values?.[name] ?? ""),
  }),
}));

const mockNames = vi.mocked(listContactNames);

function makeMessage(overrides: Partial<Message> = {}): Message {
  return {
    id: "m1", account_id: "a1", remote_id: "r1", message_id_header: null, in_reply_to: null,
    references_header: null, thread_id: "t1", subject: "Subject", snippet: "", from_address: "Wang@Example.com",
    from_name: "", to_list: [], cc_list: [], bcc_list: [], body_text: "", body_html_raw: "",
    has_attachments: false, body_state: "complete", is_read: true, is_starred: false, is_draft: false,
    date: 1_700_000_000, remote_version: null, is_deleted: false, deleted_at: null, created_at: 1, updated_at: 1,
    ...overrides,
  };
}

function makeThread(overrides: Partial<ThreadSummary>): ThreadSummary {
  return {
    thread_id: "t1", account_id: "a1", subject: "Subject", snippet: "", last_date: 1, message_count: 1,
    unread_count: 0, is_starred: false, participants: [], participant_addresses: [], has_attachments: false,
    ...overrides,
  };
}

function renderWithContacts(ui: ReactElement) {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={queryClient}>
      <ContactNamesProvider>{ui}</ContactNamesProvider>
    </QueryClientProvider>,
  );
  return queryClient;
}

const row = (message: Message, folderRole?: "sent") => (
  <MessageItem message={message} isSelected={false} onClick={vi.fn()} folderRole={folderRole} />
);
const TITLE = "王小明 <Wang@Example.com>";

describe("contact names in mail views", () => {
  beforeEach(() => {
    mockNames.mockReset();
    mockNames.mockResolvedValue([
      { name: "王小明", address: "wang@example.com" },
      { name: "王小明", address: "wang@home.example" },
    ]);
  });

  it("names a sender without a name in the message list, for every address of the contact", async () => {
    renderWithContacts(
      <>
        {row(makeMessage())}
        {row(makeMessage({ id: "m2", from_address: "wang@home.example" }))}
      </>,
    );
    expect(await screen.findAllByText("王小明")).toHaveLength(2);
    expect(screen.getByTitle(TITLE)).toBeTruthy();
    expect(mockNames).toHaveBeenCalledTimes(1);
  });

  it("keeps the name in the mail, unless it only repeats the address", async () => {
    renderWithContacts(
      <>
        {row(makeMessage({ from_name: "Wang (Sales)" }))}
        {row(makeMessage({ id: "m2", from_name: "wang@example.com" }))}
        {row(makeMessage({ id: "m3", from_address: "stranger@example.com" }))}
      </>,
    );
    expect(await screen.findAllByText("王小明")).toHaveLength(1);
    expect(screen.getByText("Wang (Sales)")).toBeTruthy();
    expect(screen.getByText("stranger@example.com")).toBeTruthy();
  });

  it("does not take a name that is a contact's address for that contact", async () => {
    renderWithContacts(
      <>
        {row(makeMessage())}
        <ThreadItem
          thread={makeThread({ participants: ["wang@example.com"], participant_addresses: ["evil@bad.example"] })}
          isSelected={false}
          onClick={vi.fn()}
          folderIds={[]}
        />
      </>,
    );
    expect(await screen.findAllByText("王小明")).toHaveLength(1);
    expect(screen.getByTitle("wang@example.com <evil@bad.example>")).toBeTruthy();
  });

  it("names recipients in Sent", async () => {
    renderWithContacts(row(makeMessage({
      from_name: "Me",
      to_list: [{ name: null, address: "wang@example.com" }, { name: "Bob", address: "bob@example.com" }],
    }), "sent"));
    expect(await screen.findByText("王小明, Bob")).toBeTruthy();
  });

  it("names thread participants, bubbles, recipients, search hits and board cards", async () => {
    const hit: SearchHit = {
      message_id: "m1", score: 1, snippet: "", subject: "Subject", from_address: "Wang@Example.com", from_name: "", date: 1,
    };
    renderWithContacts(
      <>
        <div data-testid="thread">
          <ThreadItem
            thread={makeThread({ participants: ["Wang@Example.com"], participant_addresses: ["Wang@Example.com"] })}
            isSelected={false}
            onClick={vi.fn()}
            folderIds={[]}
          />
        </div>
        <div data-testid="bubble"><ThreadMessageBubble message={makeMessage()} /></div>
        <div data-testid="recipients">
          <MessageParticipants accountId="a1" groups={[{ label: "To:", participants: [{ name: null, address: "Wang@Example.com" }] }]} />
        </div>
        <div data-testid="search"><SearchResultItem hit={hit} isSelected={false} onClick={vi.fn()} /></div>
        <div data-testid="kanban">
          <KanbanCard id="m1" column="todo" message={makeMessage()} onRemove={vi.fn()} onToggleDone={vi.fn()} onOpen={vi.fn()} />
        </div>
      </>,
    );
    for (const id of ["thread", "bubble", "recipients", "search", "kanban"]) {
      await waitFor(() => expect(screen.getByTestId(id).textContent, id).toContain("王小明"));
    }
    for (const id of ["thread", "recipients", "search", "kanban"]) {
      expect(screen.getByTestId(id).querySelector(`[title="${TITLE}"]`), id).toBeTruthy();
    }
  });

  it("follows a renamed and a deleted contact when contacts are refreshed", async () => {
    const queryClient = renderWithContacts(row(makeMessage()));
    await screen.findByText("王小明");

    mockNames.mockResolvedValue([{ name: "王总", address: "wang@example.com" }]);
    await act(() => queryClient.invalidateQueries({ queryKey: contactsQueryRoot }));
    expect(await screen.findByText("王总")).toBeTruthy();

    mockNames.mockResolvedValue([]);
    await act(() => queryClient.invalidateQueries({ queryKey: contactsQueryRoot }));
    expect(await screen.findByText("Wang@Example.com")).toBeTruthy();
  });
});
