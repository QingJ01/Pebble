import { useLayoutEffect, useRef, useState, type RefObject } from "react";
import {
  Reply, ReplyAll, Forward, Star, StarOff, Archive, Trash2, LayoutGrid, RotateCcw, FolderInput, MoreHorizontal,
  SlidersHorizontal,
} from "lucide-react";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { invalidateKanbanQueries, useIsInKanban } from "@/hooks/queries/useKanbanCardsQuery";
import { addKanbanCard } from "@/hooks/mutations/useKanbanMutations";
import { runMailAction, trashConfirmCopy } from "@/hooks/mutations/mailActions";
import { toastError, useToastStore } from "@/stores/toast.store";
import { useConfirmStore } from "@/stores/confirm.store";
import { useUpdateFlagsMutation } from "@/hooks/mutations/useUpdateFlagsMutation";
import { useComposeStore } from "@/stores/compose.store";
import { useUIStore } from "@/stores/ui.store";
import { READER_TOOLBAR_ACTIONS, READER_TOOLBAR_LABELS, type ReaderToolbarAction } from "@/lib/readerToolbar";
import { restoreMessage } from "@/lib/api";
import type { Message } from "@/lib/api";
import {
  patchMessagesCache,
  snapshotMessagesCache,
  restoreMessagesCache,
} from "@/hooks/queries";
import IconButton from "./ui/IconButton";
import ContextMenu, { useContextMenuState, type ContextMenuItem, type ContextMenuPosition } from "./ContextMenu";
import { MoveToDialog, moveDisabledReason } from "./MoveToButton";
import "./mail-list.css";

interface Props {
  message: Message;
  folderRole?: string | null;
  onBack: () => void;
  /** Reopen this message after an archive/delete failed (the list was rolled back). */
  onReopen?: (messageId: string) => void;
  onMessageUpdate: (msg: Message) => void;
}

type KanbanColumn = "todo" | "waiting" | "done";

/** Toolbar button (--control-md 32) + gap (--space-1 4). */
const BUTTON_STEP = 36;
/** .toolbar-separator: 1px + --space-1 margin each side. */
const SEPARATOR_WIDTH = 9;
/** In a narrow pane these stay in the toolbar; the other actions collapse into More. */
const KEPT_WHEN_NARROW: ReadonlySet<ReaderToolbarAction> = new Set(["archive"]);
/** The More menu draws a separator after these (the compose actions). */
const COMPOSE_ACTIONS: ReadonlySet<ReaderToolbarAction> = new Set(["reply-all", "forward"]);

/**
 * True when `ref` is narrower than `minWidth` (ResizeObserver). Without
 * ResizeObserver (old engines, tests) it reports false: everything visible.
 */
export function useIsNarrower(ref: RefObject<HTMLElement | null>, minWidth: number): boolean {
  const [narrow, setNarrow] = useState(false);
  useLayoutEffect(() => {
    const element = ref.current;
    if (!element || typeof ResizeObserver === "undefined") return;
    const measure = (width: number) => setNarrow(width > 0 && width < minWidth);
    measure(element.getBoundingClientRect().width);
    const observer = new ResizeObserver((entries) => {
      const entry = entries[entries.length - 1];
      measure(entry?.contentRect?.width ?? element.getBoundingClientRect().width);
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, [ref, minWidth]);
  return narrow;
}

export default function MessageActionToolbar({
  message,
  folderRole,
  onBack,
  onReopen,
  onMessageUpdate,
}: Props) {
  const { t } = useTranslation();
  const openCompose = useComposeStore((s) => s.openCompose);
  const queryClient = useQueryClient();
  const flagsMutation = useUpdateFlagsMutation();
  const inKanban = useIsInKanban(message.id);
  const kanbanButtonRef = useRef<HTMLButtonElement>(null);
  const [kanbanMenu, setKanbanMenu] = useState<ContextMenuPosition | null>(null);
  const [busy, setBusy] = useState(false);
  const toolbarRef = useRef<HTMLDivElement>(null);
  const moreButtonRef = useRef<HTMLButtonElement>(null);
  const replyButtonRef = useRef<HTMLButtonElement>(null);
  const [moreMenu, setMoreMenu] = useState<ContextMenuPosition | null>(null);
  const [moveOpen, setMoveOpen] = useState(false);
  const hiddenActions = useUIStore((s) => s.readerToolbarHidden);
  const setActionHidden = useUIStore((s) => s.setReaderToolbarActionHidden);
  const customizeMenu = useContextMenuState();

  function invalidateMessageViews(includeUnreadCounts = false) {
    queryClient.invalidateQueries({ queryKey: ["messages"] });
    queryClient.invalidateQueries({ queryKey: ["threads"] });
    // Deleted/moved messages drop off the board.
    void invalidateKanbanQueries(queryClient);
    if (includeUnreadCounts) {
      queryClient.invalidateQueries({ queryKey: ["folder-unread-counts"] });
    }
  }

  async function handleAddToKanban(column: KanbanColumn) {
    try {
      await addKanbanCard(message.id, column, queryClient);
      useToastStore.getState().addToast({
        message: t("messageActions.kanbanSuccess", "Added to kanban board"),
        type: "success",
      });
    } catch (error) {
      toastError(error, "messageActions.kanbanFailed");
    }
  }

  async function handleMoveAction(kind: "archive" | "trash") {
    if (busy) return;
    setBusy(true);
    try {
      await runMailAction(queryClient, kind, [message], {
        confirm: (plan) => useConfirmStore.getState().confirm({ ...trashConfirmCopy(plan), destructive: true }),
        onRemoved: () => onBack(),
        onFailed: () => onReopen?.(message.id),
      });
    } finally {
      setBusy(false);
    }
  }

  async function handleRestore() {
    const previousLists = snapshotMessagesCache(queryClient);
    patchMessagesCache(queryClient, (page) => page.filter((m) => m.id !== message.id));
    try {
      await restoreMessage(message.id);
      invalidateMessageViews(true);
      useToastStore.getState().addToast({
        message: t("messageActions.restoreSuccess", "Message restored to inbox"),
        type: "success",
      });
      onBack();
    } catch (error) {
      restoreMessagesCache(queryClient, previousLists);
      toastError(error, "messageActions.restoreFailed");
    }
  }

  function openKanbanMenu() {
    const rect = kanbanButtonRef.current?.getBoundingClientRect();
    setKanbanMenu({ x: rect?.left ?? 0, y: (rect?.bottom ?? 0) + 4 });
  }

  const starLabel = message.is_starred ? t("messageActions.unstar") : t("messageActions.star");
  const isArchiveFolder = folderRole === "archive";
  const archiveLabel = isArchiveFolder ? t("messageActions.unarchive", "Unarchive") : t("messageActions.archive");
  const isTrash = folderRole === "trash";
  const moveLabel = t("folderManagement.moveTo", "Move to folder");
  const moveBlocked = moveDisabledReason([message], t);

  // Reply, Delete (and Restore in Trash) always stay. The user can hide the
  // other buttons (#144); in a reading pane too narrow for one row, all but
  // Archive collapse as well. Both end up in the More menu.
  const isHidden = (action: ReaderToolbarAction) => hiddenActions.includes(action);
  const shownCount = READER_TOOLBAR_ACTIONS.filter((action) => !isHidden(action)).length;
  const fullButtonCount = 2 + shownCount + (isTrash ? 1 : 0) + (hiddenActions.length > 0 ? 1 : 0);
  const narrow = useIsNarrower(toolbarRef, fullButtonCount * BUTTON_STEP + SEPARATOR_WIDTH);
  const shows = (action: ReaderToolbarAction) => !isHidden(action) && (!narrow || KEPT_WHEN_NARROW.has(action));
  const collapsed = READER_TOOLBAR_ACTIONS.filter((action) => !shows(action));

  function toggleStar() {
    flagsMutation.mutate(
      { messageId: message.id, isStarred: !message.is_starred },
      { onSuccess: () => onMessageUpdate({ ...message, is_starred: !message.is_starred }) },
    );
  }

  function openMoreMenu() {
    const rect = moreButtonRef.current?.getBoundingClientRect();
    setMoreMenu({ x: rect?.left ?? 0, y: (rect?.bottom ?? 0) + 4 });
  }

  function openCustomizeFromMore() {
    const rect = moreButtonRef.current?.getBoundingClientRect();
    customizeMenu.openAt(rect?.left ?? 0, (rect?.bottom ?? 0) + 4, moreButtonRef.current);
  }

  const menuItemFor: Record<ReaderToolbarAction, ContextMenuItem> = {
    "reply-all": { id: "reply-all", label: t("messageActions.replyAll"), icon: <ReplyAll size={14} />, onSelect: () => openCompose("reply-all", message) },
    forward: { id: "forward", label: t("messageActions.forward"), icon: <Forward size={14} />, onSelect: () => openCompose("forward", message) },
    star: {
      id: "star",
      label: starLabel,
      icon: message.is_starred ? <StarOff size={14} /> : <Star size={14} />,
      onSelect: toggleStar,
    },
    archive: {
      id: "archive",
      label: archiveLabel,
      icon: isArchiveFolder ? <RotateCcw size={14} /> : <Archive size={14} />,
      onSelect: () => void handleMoveAction("archive"),
    },
    move: {
      id: "move",
      label: t("folderManagement.moveToMenu", "Move to…"),
      icon: <FolderInput size={14} />,
      onSelect: () => setMoveOpen(true),
      disabled: moveBlocked !== null,
    },
    kanban: {
      id: "kanban",
      label: t("messageActions.addToKanban"),
      icon: <LayoutGrid size={14} />,
      onSelect: () => void handleAddToKanban("todo"),
    },
  };

  const overflowItems: ContextMenuItem[] = [
    ...collapsed.map((action, index) => ({
      ...menuItemFor[action],
      separatorBefore: index > 0 && COMPOSE_ACTIONS.has(collapsed[index - 1]) && !COMPOSE_ACTIONS.has(action),
    })),
    {
      id: "customize",
      label: t("messageActions.customizeToolbar", "Customize toolbar…"),
      icon: <SlidersHorizontal size={14} />,
      onSelect: openCustomizeFromMore,
      separatorBefore: collapsed.length > 0,
    },
  ];

  // Right-click the toolbar (or Customize toolbar… in More): tick the buttons to show.
  const customizeItems: ContextMenuItem[] = READER_TOOLBAR_ACTIONS.map((action) => ({
    id: action,
    label: t(READER_TOOLBAR_LABELS[action].key, READER_TOOLBAR_LABELS[action].fallback),
    checked: !isHidden(action),
    onSelect: () => setActionHidden(action, !isHidden(action)),
  }));

  return (
    <div
      ref={toolbarRef}
      role="toolbar"
      aria-label={t("messageActions.toolbar", "Message actions")}
      className={narrow ? "message-toolbar message-toolbar--narrow" : "message-toolbar"}
      // Only from the toolbar's own buttons: menus and the Move dialog are
      // portaled but their React events still bubble here.
      onContextMenu={(event) => {
        if (toolbarRef.current?.contains(event.target as Node)) customizeMenu.openFromMouse(event);
      }}
      onKeyDown={(event) => {
        if (toolbarRef.current?.contains(event.target as Node)) customizeMenu.handleTriggerKeyDown(event);
      }}
    >
      <IconButton ref={replyButtonRef} size="md" label={t("messageActions.reply")} icon={<Reply size={16} />} onClick={() => openCompose("reply", message)} />
      {shows("reply-all") && (
        <IconButton size="md" label={t("messageActions.replyAll")} icon={<ReplyAll size={16} />} onClick={() => openCompose("reply-all", message)} />
      )}
      {shows("forward") && (
        <IconButton size="md" label={t("messageActions.forward")} icon={<Forward size={16} />} onClick={() => openCompose("forward", message)} />
      )}
      {shows("star") && (
        <IconButton
          size="md"
          label={starLabel}
          pressed={message.is_starred}
          icon={<Star size={16} fill={message.is_starred ? "currentColor" : "none"} />}
          onClick={toggleStar}
        />
      )}
      {shows("archive") && (
        <IconButton
          size="md"
          label={archiveLabel}
          icon={isArchiveFolder ? <RotateCcw size={16} /> : <Archive size={16} />}
          onClick={() => void handleMoveAction("archive")}
        />
      )}
      {isTrash && (
        <IconButton
          size="md"
          label={t("messageActions.restore", "Restore")}
          icon={<RotateCcw size={16} />}
          onClick={() => void handleRestore()}
        />
      )}
      {shows("move") && (
        <IconButton
          size="md"
          label={moveLabel}
          tooltip={moveBlocked ?? moveLabel}
          icon={<FolderInput size={16} />}
          disabled={moveBlocked !== null}
          onClick={() => setMoveOpen(true)}
        />
      )}
      {shows("kanban") && (
        <IconButton
          ref={kanbanButtonRef}
          size="md"
          label={t("messageActions.addToKanban")}
          icon={<LayoutGrid size={16} />}
          aria-haspopup="menu"
          aria-expanded={kanbanMenu !== null}
          pressed={inKanban}
          onClick={openKanbanMenu}
        />
      )}
      {collapsed.length > 0 && (
        <IconButton
          ref={moreButtonRef}
          size="md"
          label={t("messageActions.moreActions", "More actions")}
          icon={<MoreHorizontal size={16} />}
          aria-haspopup="menu"
          aria-expanded={moreMenu !== null}
          onClick={openMoreMenu}
        />
      )}
      {/* Destructive action kept apart from the safe ones. */}
      <span className="toolbar-separator" aria-hidden="true" />
      <IconButton
        size="md"
        variant="danger"
        label={isTrash ? t("messageActions.deletePermanently", "Delete permanently") : t("messageActions.delete")}
        icon={<Trash2 size={16} />}
        onClick={() => void handleMoveAction("trash")}
      />
      {kanbanMenu && (
        <ContextMenu
          label={t("messageActions.addToKanban")}
          position={kanbanMenu}
          onClose={() => setKanbanMenu(null)}
          restoreFocusTo={kanbanButtonRef.current}
          items={([
            { col: "todo" as const, label: t("kanban.todo", "To Do") },
            { col: "waiting" as const, label: t("kanban.waiting", "Waiting") },
            { col: "done" as const, label: t("kanban.done", "Done") },
          ]).map(({ col, label }) => ({ id: col, label, onSelect: () => void handleAddToKanban(col) }))}
        />
      )}
      {moreMenu && (
        <ContextMenu
          label={t("messageActions.moreActions", "More actions")}
          position={moreMenu}
          onClose={() => setMoreMenu(null)}
          restoreFocusTo={moreButtonRef.current}
          items={overflowItems}
        />
      )}
      {customizeMenu.position && (
        <ContextMenu
          label={t("messageActions.customizeToolbarMenu", "Show in toolbar")}
          position={customizeMenu.position}
          onClose={customizeMenu.close}
          restoreFocusTo={customizeMenu.trigger === toolbarRef.current ? undefined : customizeMenu.trigger}
          // The button that opened it may be gone: hidden, or More once nothing is left in it.
          fallbackFocus={() => replyButtonRef.current}
          items={customizeItems}
        />
      )}
      <MoveToDialog
        messages={[message]}
        open={moveOpen}
        onClose={() => setMoveOpen(false)}
        onMoved={(ids) => { if (ids.includes(message.id)) onBack(); }}
      />
    </div>
  );
}
