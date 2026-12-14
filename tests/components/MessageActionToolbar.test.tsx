import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Message } from "../../src/lib/api";

const mocks = vi.hoisted(() => ({
  queryClient: {
    invalidateQueries: vi.fn(),
  },
  archiveMessage: vi.fn(),
  deleteMessage: vi.fn(),
  restoreMessage: vi.fn(),
  patchMessagesCache: vi.fn(),
  snapshotMessagesCache: vi.fn(),
  restoreMessagesCache: vi.fn(),
  addToast: vi.fn(),
  openCompose: vi.fn(),
  addCard: vi.fn(),
  invalidateKanbanQueries: vi.fn(),
  mutate: vi.fn(),
  runMailAction: vi.fn(),
  toastError: vi.fn(),
  confirm: vi.fn(),
}));

vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => {} },
  useTranslation: () => ({
    t: (key: string, fallback?: string) => {
      const labels: Record<string, string> = {
        "messageActions.reply": "Reply",
        "messageActions.replyAll": "Reply all",
        "messageActions.forward": "Forward",
        "messageActions.star": "Star",
        "messageActions.unstar": "Unstar",
        "messageActions.archive": "Archive",
        "messageActions.unarchive": "Unarchive",
        "messageActions.restore": "Restore",
        "messageActions.delete": "Delete",
        "messageActions.addToKanban": "Add to kanban",
        "common.delete": "Delete",
        "messageActions.deletePermanently": "Delete permanently",
        "messageActions.moreActions": "More actions",
        "folderManagement.moveTo": "Move to folder",
        "folderManagement.moveToMenu": "Move to…",
      };
      return labels[key] ?? fallback ?? key;
    },
  }),
}));

vi.mock("@tanstack/react-query", () => ({
  useQueryClient: () => mocks.queryClient,
}));

vi.mock("../../src/hooks/mutations/useUpdateFlagsMutation", () => ({
  useUpdateFlagsMutation: () => ({ mutate: mocks.mutate }),
}));

vi.mock("../../src/hooks/queries", () => ({
  patchMessagesCache: mocks.patchMessagesCache,
  snapshotMessagesCache: mocks.snapshotMessagesCache,
  restoreMessagesCache: mocks.restoreMessagesCache,
}));

vi.mock("../../src/lib/api", () => ({
  archiveMessage: mocks.archiveMessage,
  deleteMessage: mocks.deleteMessage,
  restoreMessage: mocks.restoreMessage,
}));

vi.mock("../../src/stores/compose.store", () => ({
  useComposeStore: (selector: (state: { openCompose: typeof mocks.openCompose }) => unknown) =>
    selector({ openCompose: mocks.openCompose }),
}));

vi.mock("../../src/hooks/queries/useKanbanCardsQuery", () => ({
  useIsInKanban: () => false,
  invalidateKanbanQueries: mocks.invalidateKanbanQueries,
}));

vi.mock("../../src/hooks/mutations/useKanbanMutations", () => ({
  addKanbanCard: mocks.addCard,
}));

vi.mock("../../src/stores/toast.store", () => ({
  useToastStore: {
    getState: () => ({ addToast: mocks.addToast }),
  },
  toastError: mocks.toastError,
}));

vi.mock("../../src/stores/confirm.store", () => ({
  useConfirmStore: { getState: () => ({ confirm: mocks.confirm }) },
}));

vi.mock("../../src/hooks/mutations/mailActions", () => ({
  runMailAction: mocks.runMailAction,
  trashConfirmCopy: () => ({ title: "Delete", message: "m", confirmLabel: "Delete" }),
}));

import MessageActionToolbar from "../../src/components/MessageActionToolbar";
import { useUIStore } from "../../src/stores/ui.store";

function makeMessage(): Message {
  return {
    id: "message-1",
    account_id: "account-1",
    remote_id: "remote-message-1",
    message_id_header: null,
    in_reply_to: null,
    references_header: null,
    thread_id: null,
    subject: "Subject",
    snippet: "Snippet",
    from_address: "sender@example.com",
    from_name: "Sender",
    to_list: [],
    cc_list: [],
    bcc_list: [],
    has_attachments: false,
    is_read: false,
    is_starred: false,
    is_draft: false,
    date: 1_700_000_000,
    remote_version: null,
    is_deleted: false,
    deleted_at: null,
    created_at: 1_700_000_000,
    updated_at: 1_700_000_000,
    body_text: "Body",
    body_html_raw: "",
  };
}

describe("MessageActionToolbar", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    useUIStore.setState({ readerToolbarHidden: [] });
    mocks.snapshotMessagesCache.mockReturnValue({ messages: "snapshot" });
    mocks.restoreMessage.mockResolvedValue(undefined);
    mocks.runMailAction.mockImplementation(async (_client, _kind, _messages, options) => {
      options?.onRemoved?.(["message-1"]);
      return { ok: true, count: 1 };
    });
  });

  it("archives through the shared undoable action and leaves the detail view", async () => {
    const onBack = vi.fn();
    render(
      <MessageActionToolbar
        message={makeMessage()}
        onBack={onBack}
        onMessageUpdate={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Archive" }));

    await waitFor(() => expect(mocks.runMailAction).toHaveBeenCalledWith(
      mocks.queryClient, "archive", [expect.objectContaining({ id: "message-1" })], expect.anything(),
    ));
    expect(onBack).toHaveBeenCalled();
  });

  it("reopens the message when the archive fails and the list is rolled back", async () => {
    mocks.runMailAction.mockImplementationOnce(async (_client, _kind, _messages, options) => {
      options?.onRemoved?.(["message-1"]);
      options?.onFailed?.(["message-1"]);
      return { ok: false, count: 0 };
    });
    const onBack = vi.fn();
    const onReopen = vi.fn();
    render(
      <MessageActionToolbar
        message={makeMessage()}
        onBack={onBack}
        onReopen={onReopen}
        onMessageUpdate={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Archive" }));

    await waitFor(() => expect(onReopen).toHaveBeenCalledWith("message-1"));
    expect(onBack).toHaveBeenCalled();
  });

  it("moves to trash without its own confirm dialog; confirmation is left to non-undoable plans", async () => {
    render(
      <MessageActionToolbar
        message={makeMessage()}
        onBack={vi.fn()}
        onMessageUpdate={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Delete" }));

    await waitFor(() => expect(mocks.runMailAction).toHaveBeenCalledWith(
      mocks.queryClient, "trash", [expect.objectContaining({ id: "message-1" })],
      expect.objectContaining({ confirm: expect.any(Function) }),
    ));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(mocks.confirm).not.toHaveBeenCalled();
  });

  it("labels delete as permanent in Trash and separates it from safe actions", () => {
    const { container } = render(
      <MessageActionToolbar
        message={makeMessage()}
        folderRole="trash"
        onBack={vi.fn()}
        onMessageUpdate={vi.fn()}
      />,
    );

    const del = screen.getByRole("button", { name: "Delete permanently" });
    expect(del.previousElementSibling?.className).toContain("toolbar-separator");
    expect(container.querySelector('[role="toolbar"]')).toBeTruthy();
  });

  it("exposes the star toggle state", () => {
    render(
      <MessageActionToolbar
        message={{ ...makeMessage(), is_starred: true }}
        onBack={vi.fn()}
        onMessageUpdate={vi.fn()}
      />,
    );

    expect(screen.getByRole("button", { name: "Unstar" }).getAttribute("aria-pressed")).toBe("true");
  });

  it("refreshes folder unread counts after restore from the detail toolbar", async () => {
    render(
      <MessageActionToolbar
        message={makeMessage()}
        folderRole="trash"
        onBack={vi.fn()}
        onMessageUpdate={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Restore" }));

    await waitFor(() => expect(mocks.restoreMessage).toHaveBeenCalledWith("message-1"));
    expect(mocks.queryClient.invalidateQueries).toHaveBeenCalledWith({ queryKey: ["folder-unread-counts"] });
  });

  it("opens the kanban column picker as a keyboard menu", () => {
    render(
      <MessageActionToolbar
        message={makeMessage()}
        onBack={vi.fn()}
        onMessageUpdate={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Add to kanban" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Waiting" }));

    expect(mocks.addCard).toHaveBeenCalledWith("message-1", "waiting", mocks.queryClient);
  });
  describe("narrow reading pane", () => {
    const original = globalThis.ResizeObserver;
    let rectSpy: ReturnType<typeof vi.spyOn>;

    beforeEach(() => {
      // A 240px-wide toolbar: too narrow for every action in one row.
      rectSpy = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(
        { width: 240, height: 40, top: 0, left: 0, right: 240, bottom: 40, x: 0, y: 0, toJSON: () => ({}) } as DOMRect,
      );
      globalThis.ResizeObserver = class {
        constructor(private callback: ResizeObserverCallback) {}
        observe(target: Element) {
          this.callback([{ target, contentRect: { width: 240 } } as unknown as ResizeObserverEntry], this as unknown as ResizeObserver);
        }
        unobserve() {}
        disconnect() {}
      } as unknown as typeof ResizeObserver;
    });

    afterEach(() => {
      rectSpy.mockRestore();
      globalThis.ResizeObserver = original;
    });

    it("keeps reply, archive and delete visible and moves the rest into More", () => {
      render(<MessageActionToolbar message={makeMessage()} onBack={vi.fn()} onMessageUpdate={vi.fn()} />);

      expect(screen.getByRole("button", { name: "Reply" })).toBeTruthy();
      expect(screen.getByRole("button", { name: "Archive" })).toBeTruthy();
      expect(screen.getByRole("button", { name: "Delete" })).toBeTruthy();
      expect(screen.queryByRole("button", { name: "Forward" })).toBeNull();
      expect(screen.queryByRole("button", { name: "Reply all" })).toBeNull();
      expect(screen.queryByRole("button", { name: "Add to kanban" })).toBeNull();

      const more = screen.getByRole("button", { name: "More actions" });
      expect(more.getAttribute("aria-haspopup")).toBe("menu");
      fireEvent.click(more);

      for (const name of ["Reply all", "Forward", "Star", "Move to…", "Add to kanban"]) {
        expect(screen.getByRole("menuitem", { name })).toBeTruthy();
      }
      fireEvent.click(screen.getByRole("menuitem", { name: "Forward" }));
      expect(mocks.openCompose).toHaveBeenCalledWith("forward", expect.objectContaining({ id: "message-1" }));
      expect(screen.queryByRole("menu")).toBeNull();
    });

    it("keeps the destructive action last, after the separator", () => {
      render(<MessageActionToolbar message={makeMessage()} folderRole="trash" onBack={vi.fn()} onMessageUpdate={vi.fn()} />);

      const del = screen.getByRole("button", { name: "Delete permanently" });
      expect(del.previousElementSibling?.className).toContain("toolbar-separator");
      expect(screen.getByRole("button", { name: "Restore" })).toBeTruthy();
    });
  });

  describe("customizing the toolbar (#144)", () => {
    it("leaves hidden buttons out of the row but keeps them in More", () => {
      useUIStore.setState({ readerToolbarHidden: ["forward", "kanban"] });
      render(<MessageActionToolbar message={makeMessage()} onBack={vi.fn()} onMessageUpdate={vi.fn()} />);

      expect(screen.queryByRole("button", { name: "Forward" })).toBeNull();
      expect(screen.queryByRole("button", { name: "Add to kanban" })).toBeNull();
      expect(screen.getByRole("button", { name: "Reply all" })).toBeTruthy();
      expect(screen.getByRole("button", { name: "Move to folder" })).toBeTruthy();

      fireEvent.click(screen.getByRole("button", { name: "More actions" }));
      const items = screen.getAllByRole("menuitem").map((item) => item.textContent);
      expect(items).toEqual(["Forward", "Add to kanban", "Customize toolbar…"]);

      fireEvent.click(screen.getByRole("menuitem", { name: "Forward" }));
      expect(mocks.openCompose).toHaveBeenCalledWith("forward", expect.objectContaining({ id: "message-1" }));
    });

    it("archives from More when the Archive button is hidden", async () => {
      useUIStore.setState({ readerToolbarHidden: ["archive"] });
      render(<MessageActionToolbar message={makeMessage()} onBack={vi.fn()} onMessageUpdate={vi.fn()} />);

      expect(screen.queryByRole("button", { name: "Archive" })).toBeNull();
      fireEvent.click(screen.getByRole("button", { name: "More actions" }));
      fireEvent.click(screen.getByRole("menuitem", { name: "Archive" }));

      await waitFor(() => expect(mocks.runMailAction).toHaveBeenCalledWith(
        mocks.queryClient, "archive", [expect.objectContaining({ id: "message-1" })], expect.anything(),
      ));
    });

    it("right-clicking the toolbar opens a checklist that hides and shows buttons", () => {
      render(<MessageActionToolbar message={makeMessage()} onBack={vi.fn()} onMessageUpdate={vi.fn()} />);

      fireEvent.contextMenu(screen.getByRole("button", { name: "Reply" }), { clientX: 40, clientY: 20 });
      const menu = screen.getByRole("menu", { name: "Show in toolbar" });
      const boxes = Array.from(menu.querySelectorAll('[role="menuitemcheckbox"]'));
      expect(boxes.map((box) => [box.textContent, box.getAttribute("aria-checked")])).toEqual([
        ["Reply all", "true"],
        ["Forward", "true"],
        ["Star", "true"],
        ["Archive", "true"],
        ["Move to folder", "true"],
        ["Add to kanban", "true"],
      ]);

      fireEvent.click(screen.getByRole("menuitemcheckbox", { name: "Add to kanban" }));
      expect(useUIStore.getState().readerToolbarHidden).toEqual(["kanban"]);
      expect(screen.queryByRole("button", { name: "Add to kanban" })).toBeNull();

      // The checklist stays open, so several buttons can be changed at once.
      expect(screen.getByRole("menuitemcheckbox", { name: "Add to kanban" }).getAttribute("aria-checked")).toBe("false");
      fireEvent.click(screen.getByRole("menuitemcheckbox", { name: "Forward" }));
      expect(useUIStore.getState().readerToolbarHidden).toEqual(["forward", "kanban"]);
      fireEvent.click(screen.getByRole("menuitemcheckbox", { name: "Add to kanban" }));
      expect(useUIStore.getState().readerToolbarHidden).toEqual(["forward"]);
      expect(screen.getByRole("button", { name: "Add to kanban" })).toBeTruthy();

      fireEvent.keyDown(screen.getByRole("menu", { name: "Show in toolbar" }), { key: "Escape" });
      expect(screen.queryByRole("menu", { name: "Show in toolbar" })).toBeNull();
    });

    it("returns focus to Reply when the button that opened the checklist is gone", () => {
      useUIStore.setState({ readerToolbarHidden: ["star"] });
      render(<MessageActionToolbar message={makeMessage()} onBack={vi.fn()} onMessageUpdate={vi.fn()} />);

      const more = screen.getByRole("button", { name: "More actions" });
      more.focus();
      fireEvent.click(more);
      fireEvent.click(screen.getByRole("menuitem", { name: "Customize toolbar…" }));
      // Showing Star again leaves More empty, so the More button goes away.
      fireEvent.click(screen.getByRole("menuitemcheckbox", { name: "Star" }));
      expect(screen.queryByRole("button", { name: "More actions" })).toBeNull();

      fireEvent.keyDown(screen.getByRole("menu", { name: "Show in toolbar" }), { key: "Escape" });
      expect(document.activeElement).toBe(screen.getByRole("button", { name: "Reply" }));
    });

    it("opens the same checklist from Customize toolbar… in More", () => {
      useUIStore.setState({ readerToolbarHidden: ["star"] });
      render(<MessageActionToolbar message={makeMessage()} onBack={vi.fn()} onMessageUpdate={vi.fn()} />);

      fireEvent.click(screen.getByRole("button", { name: "More actions" }));
      fireEvent.click(screen.getByRole("menuitem", { name: "Customize toolbar…" }));

      expect(screen.getByRole("menu", { name: "Show in toolbar" })).toBeTruthy();
      expect(screen.getByRole("menuitemcheckbox", { name: "Star" }).getAttribute("aria-checked")).toBe("false");
    });

    it("doesn't open the checklist for right-clicks inside its menus", () => {
      useUIStore.setState({ readerToolbarHidden: ["star"] });
      render(<MessageActionToolbar message={makeMessage()} onBack={vi.fn()} onMessageUpdate={vi.fn()} />);

      fireEvent.click(screen.getByRole("button", { name: "More actions" }));
      fireEvent.contextMenu(screen.getByRole("menuitem", { name: "Star" }));

      expect(screen.queryByRole("menu", { name: "Show in toolbar" })).toBeNull();
    });
  });

  it("shows every action in one row when there is room (no More menu)", () => {
    render(<MessageActionToolbar message={makeMessage()} onBack={vi.fn()} onMessageUpdate={vi.fn()} />);

    expect(screen.getByRole("button", { name: "Forward" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Move to folder" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "More actions" })).toBeNull();
  });
});
