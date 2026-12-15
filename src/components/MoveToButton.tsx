import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { FolderInput } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { listFolders } from "@/lib/api";
import { getMailMoveContext, type MailMoveResult } from "@/lib/folders-api";
import { clearMovedSelection, crossesLocalBoundary, folderTree, gmailMutableFolder, invalidateFolderViews, isMoveDestination } from "@/lib/folderManagement";
import { folderIdsForSelection, folderLabel } from "@/lib/folderAggregation";
import { formatError } from "@/lib/extractErrorMessage";
import { moveMessagesWithUndo } from "@/hooks/mutations/mailActions";
import Button from "./ui/Button";
import IconButton from "./ui/IconButton";
import { useMailStore } from "@/stores/mail.store";
import FolderModal from "./FolderModal";
import { usePresence } from "@/hooks/usePresence";

export interface MoveMessage {id: string; account_id: string; is_draft: boolean; thread_id?: string | null}
/**
 * Called with the IDs that were actually moved, the folder they left (null when
 * each message had a single folder and the backend picked it) and the target.
 */
export type OnMoved = (movedIds: string[], sourceFolderId: string | null, targetFolderId: string) => void;
interface Props {messages: MoveMessage[]; disabled?: boolean; onMoved?: OnMoved; showLabel?: boolean}

/** Why these messages cannot be moved, or null. */
export function moveDisabledReason(messages: MoveMessage[], t: (key: string, fallback: string) => string): string | null {
  if (new Set(messages.map((m) => m.account_id)).size > 1) return t("folderManagement.sameAccount", "Select messages from one account");
  if (messages.some((m) => m.is_draft)) return t("folderManagement.draftsProtected", "Drafts cannot be moved; finish editing first");
  return null;
}

export default function MoveToButton(props: Props) {
  const {t} = useTranslation();
  const [open,setOpen] = useState(false);
  const label = t("folderManagement.moveTo", "Move to folder");
  const blocked = moveDisabledReason(props.messages, t);
  const disabled = props.disabled || !!blocked || !props.messages.length;
  const onClick = (e: React.MouseEvent) => {e.stopPropagation();setOpen(true);};
  return <>
    {props.showLabel
      ? <Button variant="ghost" size="sm" icon={<FolderInput size={14}/>} disabled={disabled} title={blocked ?? label} onClick={onClick}>{label}</Button>
      : <IconButton label={label} tooltip={blocked ?? label} icon={<FolderInput size={14}/>} disabled={disabled} onClick={onClick}/>}
    <MoveToDialog messages={props.messages} open={open} onClose={() => setOpen(false)} onMoved={props.onMoved}/>
  </>;
}

/**
 * The move-to-folder picker on its own, for menus: keep it rendered and toggle
 * `open` (it plays its exit animation). The selection is snapshotted on open.
 */
export function MoveToDialog({messages, open, onClose, onMoved}: {messages: MoveMessage[]; open: boolean; onClose: () => void; onMoved?: OnMoved}) {
  const presence = usePresence(open);
  if (!presence.mounted || messages.length === 0) return null;
  return <MovePicker messages={messages} open={open} onClose={onClose} onMoved={onMoved}/>;
}

/**
 * Search form of a folder name: lowercased, with accents (NFD combining marks) stripped, so
 * "cafe" finds "Café". NFC afterwards recomposes the rest (Hangul, kana), keeping its length.
 */
const fold = (text: string) => text.toLowerCase().normalize("NFD").replace(/[\u0300-\u036f]/g, "").normalize("NFC");

function MovePicker({messages,onMoved,onClose,open = true}: {messages: MoveMessage[]; onMoved?: OnMoved; onClose: () => void; open?: boolean}) {
  const {t} = useTranslation();
  const client = useQueryClient();
  // Snapshot selection on open; background refetches cannot retarget this dialog.
  const [selection] = useState(messages);
  const accountId = selection[0].account_id;
  const ids = selection.map((m) => m.id);
  const [source,setSource] = useState<string | null>(null);
  const [busy,setBusy] = useState(false);
  const [error,setError] = useState("");
  const [result,setResult] = useState<MailMoveResult | null>(null);
  const {data:folders = [],isLoading:foldersLoading,error:folderError} = useQuery({queryKey:["folders",accountId],queryFn:() => listFolders(accountId)});
  const {data:context,isLoading:contextLoading,error:contextError} = useQuery({queryKey:["mail-move-context",accountId,...ids],queryFn:() => getMailMoveContext(accountId,ids)});
  const memberships = context?.folder_ids_by_message ?? {};
  const commonSources = folders.filter((f) => ids.every((id) => memberships[id]?.includes(f.id)));
  const activeFolder = useMailStore.getState().activeFolderId;
  const current = folderIdsForSelection(activeFolder,folders).find((id) => commonSources.some((f) => f.id === id));
  const sourceId = source ?? current ?? (commonSources.length === 1 ? commonSources[0].id : "");
  const needsSource = ids.some((id) => (memberships[id]?.length ?? 0) > 1);
  const sourceFolder = folders.find((f) => f.id === sourceId);
  const unsupportedSource = context?.provider === "gmail" && sourceFolder && !gmailMutableFolder(sourceFolder);
  const loading = foldersLoading || contextLoading;
  const hasError = folderError || contextError;
  // `typed` is what the search box shows; `filter` is applied to the list, but not while an IME
  // (Pinyin, Kana…) is composing, so the list doesn't flicker through the Latin letters being composed.
  const [typed,setTyped] = useState("");
  const [filter,setFilter] = useState("");
  const composing = useRef(false);
  const [activeId,setActiveId] = useState<string | null>(null);
  const applyFilter = (value: string) => {setFilter(value);setActiveId(null);};
  const listRef = useRef<HTMLDivElement>(null);
  const listId = useId();
  const query = fold(filter.trim());
  // Live filter: a folder matches when the query appears anywhere in its path or in the
  // name the sidebar shows for it (the localized "Spam" for an IMAP "Junk"), which is listed.
  const destinations = folderTree(folders.filter((f) => isMoveDestination(f, context?.provider)))
    .map((entry) => ({...entry, label: entry.folder.role ? folderLabel(entry.folder, t) : entry.path}))
    .filter(({path,label}) => fold(path).includes(query) || fold(label).includes(query));
  const blocked = busy || loading || !!hasError || !!result || !!unsupportedSource || (needsSource && !sourceId);
  const targetDisabled = (folder: typeof folders[number]) => blocked || ids.some((id) => memberships[id]?.includes(folder.id)) || crossesLocalBoundary(sourceFolder, folder, context?.provider);
  const usable = (i: number) => !!destinations[i] && !targetDisabled(destinations[i].folder);
  // The highlight is kept by folder ID, so a folder list refreshed while open can't retarget Enter.
  const chosen = destinations.findIndex(({folder}) => folder.id === activeId);
  // Nothing is highlighted until the user types, presses ↑/↓ or points, so a stray Enter on open moves nothing.
  // Typing highlights the first usable match, which is then pinned like a chosen folder (below).
  const firstMatch = query && !activeId ? destinations.findIndex(({folder}) => !targetDisabled(folder)) : -1;
  const firstMatchId = firstMatch >= 0 ? destinations[firstMatch].folder.id : null;
  useLayoutEffect(() => {if (firstMatchId) setActiveId(firstMatchId);}, [firstMatchId]);
  // A highlight stays on its folder: if a refresh removes that folder or makes it unusable, nothing is
  // highlighted and Enter does nothing, instead of moving the mail to whichever match comes next.
  const activeIndex = activeId ? (usable(chosen) ? chosen : -1) : firstMatch;
  const step = (dir: 1 | -1) => {
    const from = activeIndex < 0 ? (dir === 1 ? -1 : destinations.length) : activeIndex;
    for (let i = from + dir; i >= 0 && i < destinations.length; i += dir) if (usable(i)) return setActiveId(destinations[i].folder.id);
  };
  useEffect(() => {
    listRef.current?.querySelector<HTMLElement>(`[data-index="${activeIndex}"]`)?.scrollIntoView?.({block:"nearest"});
  }, [activeIndex]);
  const move = async (targetFolder: typeof folders[number]) => {
    if (targetDisabled(targetFolder)) return;
    setBusy(true);setError("");
    try {
      const sourceByMessage = Object.fromEntries(ids.map((id) => [id, memberships[id]?.length === 1 ? memberships[id][0] : undefined]));
      const response = await moveMessagesWithUndo(client,{accountId,messageIds:ids,sourceFolderId:sourceId || null,targetFolderId:targetFolder.id,targetFolderName:targetFolder.name,sourceByMessage});
      setResult(response);clearMovedSelection(response.moved_ids,selection);invalidateFolderViews(client);
      // Close selection/detail only for messages confirmed moved. Failed IDs
      // remain selected. Keep partial failures visible until dismissed.
      onMoved?.(response.moved_ids,sourceId || null,targetFolder.id);
      if (!response.failures.length) onClose();
    } catch (e) { setError(formatError(e, { fallbackKey: "folderManagement.moveFailed", fallback: "Move failed" }));invalidateFolderViews(client); }
    finally {setBusy(false);}
  };
  const bold = (text: string) => {
    const folded = fold(text);
    // Folding can change length (e.g. an accent stored as a separate mark); then the index would not fit the original text.
    const i = query && folded.length === text.length ? folded.indexOf(query) : -1;
    return i < 0 ? text : <>{text.slice(0,i)}<strong>{text.slice(i,i + query.length)}</strong>{text.slice(i + query.length)}</>;
  };
  return <FolderModal open={open} title={t("folderManagement.moveTo", "Move to folder")} busy={busy} onClose={onClose}>
    <form onSubmit={(e) => e.preventDefault()}>
      {context?.provider === "pop3" && <p>{t("folderManagement.pop3Local", "POP3 folders and moves are stored on this device only.")}</p>}
      {needsSource && <label>{t("folderManagement.source", "Source folder")}<select className="select" disabled={busy || !!result} value={sourceId} onChange={(e) => setSource(e.target.value)}>
        <option value="">{t("folderManagement.chooseSource", "Choose the label to remove")}</option>
        {folderTree(commonSources).map(({folder,path}) => <option key={folder.id} value={folder.id}>{path}</option>)}
      </select></label>}
      <label>{t("folderManagement.destination", "Destination")}<input className="input" type="search" data-autofocus autoComplete="off" placeholder={t("folderManagement.filterFolders", "Search folders")}
        role="combobox" aria-expanded="true" aria-autocomplete="list" aria-controls={listId} aria-activedescendant={activeIndex >= 0 ? `${listId}-${activeIndex}` : undefined}
        disabled={busy || !!result} value={typed} onChange={(e) => {setTyped(e.target.value);if (!composing.current) applyFilter(e.target.value);}}
        onCompositionStart={() => {composing.current = true;}} onCompositionEnd={(e) => {composing.current = false;applyFilter(e.currentTarget.value);}}
        onKeyDown={(e) => {
          if (e.key === "Enter") e.preventDefault();
          // While an IME composes, Enter, Escape and the arrows confirm, cancel or pick candidates:
          // they must not move mail, close the dialog or move the highlight. 229 covers WebKit.
          if (e.nativeEvent.isComposing || e.keyCode === 229) return;
          if (e.key === "Escape") {
            // The overlay stack leaves Escape to an expanded combobox, so the dialog closes here.
            e.preventDefault();e.stopPropagation();
            if (typed) {setTyped("");applyFilter("");} else if (!busy) onClose();
          } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {e.preventDefault();step(e.key === "ArrowDown" ? 1 : -1);}
          else if (e.key === "Enter" && activeIndex >= 0) void move(destinations[activeIndex].folder);
        }}/></label>
      {/* Clicks in the list (a disabled row, the empty line) must not take focus from the search box. */}
      <div ref={listRef} id={listId} role="listbox" aria-label={t("folderManagement.destination", "Destination")} className="scroll-region folder-picker" onMouseDown={(e) => e.preventDefault()}>
        {destinations.map(({folder,label},i) => <div key={folder.id} id={`${listId}-${i}`} data-index={i} role="option" aria-selected={i === activeIndex} aria-disabled={targetDisabled(folder)}
          className="folder-picker__option" onMouseMove={() => {if (usable(i) && i !== activeIndex) setActiveId(folder.id);}} onClick={() => void move(folder)}>
          {bold(label)}{folder.remote_id.startsWith("__local_") ? ` (${t("folderManagement.localOnly", "On this device")})` : ""}
        </div>)}
        {!loading && !destinations.length && <div className="folder-picker__empty">{t("folderManagement.noMatches", "No folders match")}</div>}
      </div>
      <p>{t("folderManagement.moveHint", "Only folders in this account are shown. Current folders and transfers between server and device-only folders are unavailable.")}</p>
      {context?.provider === "gmail" && <p>{t("folderManagement.gmailHint", "Move removes only the selected source label. Other labels are kept.")}</p>}
      {unsupportedSource && <p role="alert">{t("folderManagement.gmailDestination", "Gmail permits moving only between user labels, Inbox, Spam and Trash.")}</p>}
      {loading && <p>{t("folderManagement.loading", "Loading folders…")}</p>}
      {busy && <p>{t("folderManagement.working", "Working…")}</p>}
      {hasError && <p role="alert">{t("folderManagement.loadFailed", "Could not load folders. Check your account and try again.")}</p>}
      {error && <p role="alert">{error}</p>}
      {result?.failures.length ? <p role="alert">{t("folderManagement.partial", {defaultValue:"{{moved}} moved; {{failed}} failed. Failed messages remain selected.",moved:result.moved_ids.length,failed:result.failures.length})}{"\n"}{result.failures.map((f) => f.error).filter((e,i,a) => a.indexOf(e) === i).join("\n")}</p> : null}
      <div className="folder-modal-actions"><Button variant={result ? "primary" : "secondary"} disabled={busy} onClick={onClose}>{result ? t("folderManagement.close", "Close") : t("folderManagement.cancel", "Cancel")}</Button></div>
    </form>
  </FolderModal>;
}
