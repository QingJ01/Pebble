/**
 * Reading-pane toolbar buttons the user can hide (#144), in toolbar order.
 * Reply and Delete (and Restore in Trash) always stay; hidden buttons move to
 * the toolbar's More menu.
 */
export const READER_TOOLBAR_ACTIONS = ["reply-all", "forward", "star", "archive", "move", "kanban"] as const;
export type ReaderToolbarAction = (typeof READER_TOOLBAR_ACTIONS)[number];

/** i18n key and English fallback naming each button in show/hide lists. */
export const READER_TOOLBAR_LABELS: Readonly<Record<ReaderToolbarAction, { key: string; fallback: string }>> = {
  "reply-all": { key: "messageActions.replyAll", fallback: "Reply all" },
  forward: { key: "messageActions.forward", fallback: "Forward" },
  star: { key: "messageActions.star", fallback: "Star" },
  archive: { key: "messageActions.archive", fallback: "Archive" },
  move: { key: "folderManagement.moveTo", fallback: "Move to folder" },
  kanban: { key: "messageActions.addToKanban", fallback: "Add to kanban" },
};

/** Keeps only known actions, in toolbar order, without duplicates. */
export function normalizeReaderToolbarHidden(actions: readonly unknown[]): ReaderToolbarAction[] {
  return READER_TOOLBAR_ACTIONS.filter((action) => actions.includes(action));
}
