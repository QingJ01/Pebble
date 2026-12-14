import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { Account, Folder } from "../../src/lib/api";
import { listFolders } from "../../src/lib/api";
import { createMailFolder, renameMailFolder, getMailMoveContext, moveMailMessages, getMailFolderParents } from "../../src/lib/folders-api";
import FolderManagementButton from "../../src/components/FolderManagementButton";
import MoveToButton from "../../src/components/MoveToButton";
import { useMailStore } from "../../src/stores/mail.store";
import { useToastStore } from "../../src/stores/toast.store";
import { folderTree } from "../../src/lib/folderManagement";
import en from "../../src/locales/folders.en.json";
import zh from "../../src/locales/folders.zh.json";

vi.mock("../../src/lib/api", () => ({ listFolders: vi.fn() }));
vi.mock("../../src/lib/folders-api", () => ({ createMailFolder: vi.fn(), renameMailFolder: vi.fn(), renameMailFolderNamespace:vi.fn(), getMailMoveContext: vi.fn(), moveMailMessages: vi.fn(), getMailFolderParents: vi.fn() }));
const labels = vi.hoisted(() => ({} as Record<string, string>));
vi.mock("react-i18next", () => ({ useTranslation: () => ({ t: (key: string, options?: string | Record<string, unknown>) => {
  if (labels[key]) return labels[key];
  if (typeof options === "string") return options;
  if (options?.defaultValue) return String(options.defaultValue).replace(/\{\{(\w+)\}\}/g, (_, name: string) => String(options[name]));
  return key;
} }) }));

const account: Account = {id:"a",email:"test@example.invalid",display_name:"Test",account_label:null,provider_display_name:null,color:null,provider:"imap",created_at:1,updated_at:1};
const folder = (id: string, overrides: Partial<Folder> = {}): Folder => ({id,account_id:"a",remote_id:id,name:id,folder_type:"folder",role:null,parent_id:null,color:null,is_system:false,sort_order:0,...overrides});
const source=folder("source"), target=folder("target"), keep=folder("keep");
const messages=[{id:"m1",account_id:"a",is_draft:false,thread_id:"t1"},{id:"m2",account_id:"a",is_draft:false,thread_id:"t1"}];
let client: QueryClient;
function mount(element: React.ReactNode) {return render(<QueryClientProvider client={client}>{element}</QueryClientProvider>);}
beforeEach(() => {
  vi.clearAllMocks();client=new QueryClient({defaultOptions:{queries:{retry:false,gcTime:0}}});
  useMailStore.setState({activeFolderId:"source",selectedMessageId:"m2",selectedThreadId:"t1",selectedMessageIds:new Set(["m1","m2"])});
  vi.mocked(listFolders).mockResolvedValue([source,target]);
  vi.mocked(getMailFolderParents).mockResolvedValue([]);
  vi.mocked(getMailMoveContext).mockResolvedValue({provider:"imap",folder_ids_by_message:{m1:["source"],m2:["source"]}});
  vi.mocked(moveMailMessages).mockResolvedValue({moved_ids:["m1","m2"],failures:[]});
});
afterEach(() => {cleanup();client.clear();for (const key of Object.keys(labels)) delete labels[key];});

describe("folder management", () => {
  it("creates beneath the selected account/parent and closes only after success", async () => {
    vi.mocked(createMailFolder).mockResolvedValue(folder("created"));const invalidation=vi.spyOn(client,"invalidateQueries");
    mount(<FolderManagementButton accounts={[{...account,provider:"pop3"}]} folders={[source]} accountId="a"/>);
    fireEvent.click(screen.getByRole("button",{name:"Manage folders"}));
    expect(screen.getByText("POP3 folders and moves are stored on this device only.")).toBeTruthy();
    fireEvent.change(screen.getByLabelText("Parent folder"),{target:{value:"source"}});fireEvent.change(screen.getByLabelText("Name"),{target:{value:"新文件夹"}});
    fireEvent.click(screen.getByRole("button",{name:"Save"}));
    await waitFor(() => expect(createMailFolder).toHaveBeenCalledWith("a","新文件夹","source"));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());expect(invalidation).toHaveBeenCalledWith({queryKey:["folders"]});
  });
  it("keeps the dialog and server error visible when creation fails", async () => {
    vi.mocked(createMailFolder).mockRejectedValue(new Error("Authentication expired"));
    mount(<FolderManagementButton accounts={[account]} folders={[]} accountId="a"/>);fireEvent.click(screen.getByRole("button",{name:"Manage folders"}));
    fireEvent.change(screen.getByLabelText("Name"),{target:{value:"New"}});fireEvent.click(screen.getByRole("button",{name:"Save"}));
    expect((await screen.findByRole("alert")).textContent).toContain("Authentication expired");expect(screen.getByRole("dialog")).toBeTruthy();
  });
  it("protects system folders and explains Gmail parent-label rename", () => {
    const inbox=folder("inbox",{is_system:true,role:"inbox"}), parent=folder("parent",{name:"Parent"}), child=folder("child",{name:"Parent/Child",parent_id:"parent"});
    mount(<FolderManagementButton accounts={[{...account,provider:"gmail"}]} folders={[inbox,parent,child]} accountId="a"/>);fireEvent.click(screen.getByRole("button",{name:"Manage folders"}));
    fireEvent.change(screen.getByLabelText("Action"),{target:{value:"rename"}});fireEvent.change(screen.getByLabelText("Folder"),{target:{value:"inbox"}});
    expect((screen.getByRole("button",{name:"Save"}) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(screen.getByLabelText("Folder"),{target:{value:"parent"}});expect(screen.getByText("folderManagement.gmailParentRename")).toBeTruthy();expect(renameMailFolder).not.toHaveBeenCalled();
  });
  it("restores keyboard focus when Escape closes the modal", () => {
    mount(<FolderManagementButton accounts={[account]} folders={[]} accountId="a"/>);const trigger=screen.getByRole("button",{name:"Manage folders"});trigger.focus();fireEvent.click(trigger);
    expect(screen.getByRole("dialog").contains(document.activeElement)).toBe(true);fireEvent.keyDown(document,{key:"Escape"});
    expect(screen.queryByRole("dialog")).toBeNull();expect(document.activeElement).toBe(trigger);
  });
  it("keeps English and Chinese feature keys complete", () => {expect(Object.keys(en.folderManagement).sort()).toEqual(Object.keys(zh.folderManagement).sort());expect(Object.values(zh.folderManagement).every(Boolean)).toBe(true);});
  it("offers nonselectable IMAP namespace parents and submits the server remote name", async () => {
    vi.mocked(getMailFolderParents).mockResolvedValue([{remote_id:"Container",name:"Container",delimiter:".",selectable:false,is_system:false}]);vi.mocked(createMailFolder).mockResolvedValue(folder("created"));
    mount(<FolderManagementButton accounts={[account]} folders={[]} accountId="a"/>);fireEvent.click(screen.getByRole("button",{name:"Manage folders"}));await screen.findByRole("option",{name:"Container"});
    fireEvent.change(screen.getByLabelText("Parent folder"),{target:{value:"Container"}});fireEvent.change(screen.getByLabelText("Name"),{target:{value:"New"}});fireEvent.click(screen.getByRole("button",{name:"Save"}));
    await waitFor(()=>expect(createMailFolder).toHaveBeenCalledWith("a","New",null,"Container"));
  });
  it("loads the chosen account even when the classic sidebar supplied only another account's folders", async () => {
    const second={...account,id:"b",email:"second@example.invalid",provider:"pop3" as const};const secondFolder=folder("b-folder",{account_id:"b",name:"B folder"});
    vi.mocked(listFolders).mockImplementation(async(id)=>id==="b"?[secondFolder]:[source]);vi.mocked(renameMailFolder).mockResolvedValue([secondFolder]);
    mount(<FolderManagementButton accounts={[account,second]} folders={[source]} accountId="a"/>);fireEvent.click(screen.getByRole("button",{name:"Manage folders"}));fireEvent.change(screen.getByLabelText("Account"),{target:{value:"b"}});fireEvent.change(screen.getByLabelText("Action"),{target:{value:"rename"}});
    await screen.findByRole("option",{name:"B folder"});fireEvent.change(screen.getByLabelText("Folder"),{target:{value:"b-folder"}});fireEvent.change(screen.getByLabelText("Name"),{target:{value:"New B"}});fireEvent.click(screen.getByRole("button",{name:"Save"}));
    await waitFor(()=>expect(renameMailFolder).toHaveBeenCalledWith("b","b-folder","New B"));
  });
  it("builds hierarchical Graph paths and terminates corrupt cycles", () => {
    const parent=folder("p",{remote_id:"opaque-p",name:"Projects"}), child=folder("c",{remote_id:"opaque-c",name:"One",parent_id:"p"});
    expect(folderTree([child,parent]).find((f)=>f.folder.id==="c")).toMatchObject({depth:1,path:"Projects / One"});
    expect(folderTree([{...parent,parent_id:"c"},child])).toHaveLength(2);
  });
});

describe("Move To", () => {
  it.each(["t1", null])("closes a successfully moved thread detail with thread ID %s", async (threadId) => {
    const message = {...messages[0],thread_id:threadId};
    useMailStore.setState({selectedThreadId:threadId ?? message.id,selectedMessageId:message.id});
    vi.mocked(moveMailMessages).mockResolvedValue({moved_ids:[message.id],failures:[]});
    mount(<MoveToButton messages={[message]}/>);fireEvent.click(screen.getByRole("button",{name:"Move to folder"}));
    await screen.findByRole("option",{name:"target"});fireEvent.click(screen.getByRole("option",{name:"target"}));
    await waitFor(()=>expect(useMailStore.getState().selectedThreadId).toBeNull());
    expect(useMailStore.getState().selectedMessageId).toBeNull();
  });
  it("does not close another thread selected while a move is pending", async () => {
    useMailStore.setState({selectedThreadId:"unrelated-thread"});
    mount(<MoveToButton messages={messages}/>);fireEvent.click(screen.getByRole("button",{name:"Move to folder"}));
    await screen.findByRole("option",{name:"target"});fireEvent.click(screen.getByRole("option",{name:"target"}));
    await waitFor(()=>expect(screen.queryByRole("dialog")).toBeNull());
    expect(useMailStore.getState().selectedThreadId).toBe("unrelated-thread");
  });
  it("offers Undo after a move, which moves the messages back to the source folder", async () => {
    useToastStore.getState().clearToasts();
    mount(<MoveToButton messages={messages}/>);fireEvent.click(screen.getByRole("button",{name:"Move to folder"}));
    await screen.findByRole("option",{name:"target"});fireEvent.click(screen.getByRole("option",{name:"target"}));
    await waitFor(()=>expect(useToastStore.getState().toasts.some((toast)=>toast.action)).toBe(true));
    const toast=useToastStore.getState().toasts.find((item)=>item.action)!;
    expect(toast.type).toBe("success");
    toast.action!.onClick();
    await waitFor(()=>expect(moveMailMessages).toHaveBeenLastCalledWith("a",["m1","m2"],"target","source"));
  });
  it("retains failed batch selections and details, and reports only moved IDs", async () => {
    vi.mocked(moveMailMessages).mockResolvedValue({moved_ids:["m1"],failures:[{message_id:"m2",error:"offline; queued"}]});const onMoved=vi.fn();
    mount(<MoveToButton messages={messages} onMoved={onMoved}/>);fireEvent.click(screen.getByRole("button",{name:"Move to folder"}));
    await screen.findByRole("option",{name:"target"});fireEvent.click(screen.getByRole("option",{name:"target"}));
    await waitFor(()=>expect(onMoved).toHaveBeenCalledWith(["m1"],"source","target"));expect(moveMailMessages).toHaveBeenCalledWith("a",["m1","m2"],"source","target");
    expect([...useMailStore.getState().selectedMessageIds]).toEqual(["m2"]);expect(useMailStore.getState().selectedMessageId).toBe("m2");expect(useMailStore.getState().selectedThreadId).toBe("t1");
    expect(screen.getByRole("alert").textContent).toContain("1 moved; 1 failed");expect(screen.getByRole("dialog")).toBeTruthy();
  });
  it("requires an explicit source for ambiguous Gmail labels and keeps other labels", async () => {
    useMailStore.setState({activeFolderId:null});vi.mocked(listFolders).mockResolvedValue([source,target,keep]);
    vi.mocked(getMailMoveContext).mockResolvedValue({provider:"gmail",folder_ids_by_message:{m1:["source","keep"]}});
    mount(<MoveToButton messages={[messages[0]]}/>);fireEvent.click(screen.getByRole("button",{name:"Move to folder"}));await screen.findByText("Move removes only the selected source label. Other labels are kept.");
    fireEvent.click(screen.getByRole("option",{name:"target"}));expect(moveMailMessages).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText("Source folder"),{target:{value:"keep"}});fireEvent.click(screen.getByRole("option",{name:"target"}));
    await waitFor(()=>expect(moveMailMessages).toHaveBeenCalledWith("a",["m1"],"keep","target"));
  });
  it("disables current/device-only targets and excludes drafts, outbox and foreign accounts", async () => {
    vi.mocked(listFolders).mockResolvedValue([source,target,folder("local",{remote_id:"__local_archive__"}),folder("drafts",{role:"drafts"}),folder("outbox",{remote_id:"__local_outbox__"})]);
    mount(<MoveToButton messages={[messages[0]]}/>);fireEvent.click(screen.getByRole("button",{name:"Move to folder"}));
    const current=await screen.findByRole("option",{name:"source"});await waitFor(()=>expect(screen.getByRole("option",{name:"target"}).getAttribute("aria-disabled")).toBe("false"));expect(current.getAttribute("aria-disabled")).toBe("true");
    expect(screen.getByRole("option",{name:/local \(On this device\)/}).getAttribute("aria-disabled")).toBe("true");expect(screen.queryByRole("option",{name:"drafts"})).toBeNull();expect(screen.queryByRole("option",{name:"outbox"})).toBeNull();
  });
  it("live-filters destinations by any part of the path and Enter moves to the highlighted match", async () => {
    vi.mocked(listFolders).mockResolvedValue([source,target,keep]);vi.mocked(moveMailMessages).mockResolvedValue({moved_ids:["m1"],failures:[]});
    mount(<MoveToButton messages={[messages[0]]}/>);fireEvent.click(screen.getByRole("button",{name:"Move to folder"}));await screen.findByRole("option",{name:"target"});
    const search=screen.getByRole("combobox",{name:"Destination"});fireEvent.change(search,{target:{value:"RGE"}});
    const opts=screen.getAllByRole("option");expect(opts.map((o)=>o.textContent)).toEqual(["target"]);expect(opts[0].getAttribute("aria-selected")).toBe("true");expect(opts[0].querySelector("strong")?.textContent).toBe("rge");
    fireEvent.change(search,{target:{value:"zzz"}});expect(screen.getByText("No folders match")).toBeTruthy();
    fireEvent.change(search,{target:{value:"t"}});
    fireEvent.keyDown(search,{key:"Enter",isComposing:true});expect(moveMailMessages).not.toHaveBeenCalled();
    fireEvent.keyDown(search,{key:"Enter"});
    await waitFor(()=>expect(moveMailMessages).toHaveBeenCalledWith("a",["m1"],"source","target"));
  });
  it("ignores accents on both sides when filtering", async () => {
    vi.mocked(listFolders).mockResolvedValue([source,target,folder("cafe",{name:"Café"}),folder("resume",{name:"Resume"})]);
    mount(<MoveToButton messages={[messages[0]]}/>);fireEvent.click(screen.getByRole("button",{name:"Move to folder"}));await screen.findByRole("option",{name:"Café"});
    const search=screen.getByRole("combobox",{name:"Destination"});
    fireEvent.change(search,{target:{value:"cafe"}});let opts=screen.getAllByRole("option");expect(opts.map((o)=>o.textContent)).toEqual(["Café"]);expect(opts[0].querySelector("strong")?.textContent).toBe("Café");
    fireEvent.change(search,{target:{value:"RÉSUMÉ"}});opts=screen.getAllByRole("option");expect(opts.map((o)=>o.textContent)).toEqual(["Resume"]);expect(opts[0].querySelector("strong")?.textContent).toBe("Resume");
  });
  it("highlights nothing on open, so Enter moves nothing until the user types or presses an arrow", async () => {
    vi.mocked(listFolders).mockResolvedValue([source,target,keep]);vi.mocked(moveMailMessages).mockResolvedValue({moved_ids:["m1"],failures:[]});
    mount(<MoveToButton messages={[messages[0]]}/>);fireEvent.click(screen.getByRole("button",{name:"Move to folder"}));await screen.findByRole("option",{name:"target"});
    const search=screen.getByRole("combobox",{name:"Destination"});
    expect(screen.getAllByRole("option").some((o)=>o.getAttribute("aria-selected")==="true")).toBe(false);expect(search.getAttribute("aria-activedescendant")).toBeNull();
    fireEvent.keyDown(search,{key:"Enter"});expect(moveMailMessages).not.toHaveBeenCalled();
    fireEvent.keyDown(search,{key:"ArrowDown"});const highlighted=screen.getAllByRole("option").find((o)=>o.getAttribute("aria-selected")==="true");
    expect(highlighted?.getAttribute("aria-disabled")).toBe("false");
    fireEvent.keyDown(search,{key:"Enter"});
    await waitFor(()=>expect(moveMailMessages).toHaveBeenCalledWith("a",["m1"],"source",highlighted?.textContent));
  });
  it("finds and lists special folders by their localized sidebar name as well as their path", async () => {
    labels["sidebar.spam"]="垃圾邮件";const junk=folder("junk",{name:"Junk",role:"spam",is_system:true});
    vi.mocked(listFolders).mockResolvedValue([source,target,junk]);vi.mocked(moveMailMessages).mockResolvedValue({moved_ids:["m1"],failures:[]});
    mount(<MoveToButton messages={[messages[0]]}/>);fireEvent.click(screen.getByRole("button",{name:"Move to folder"}));await screen.findByRole("option",{name:"垃圾邮件"});
    const search=screen.getByRole("combobox",{name:"Destination"});
    fireEvent.change(search,{target:{value:"垃圾"}});const opts=screen.getAllByRole("option");expect(opts.map((o)=>o.textContent)).toEqual(["垃圾邮件"]);expect(opts[0].querySelector("strong")?.textContent).toBe("垃圾");
    fireEvent.change(search,{target:{value:"junk"}});expect(screen.getAllByRole("option").map((o)=>o.textContent)).toEqual(["垃圾邮件"]);
    fireEvent.keyDown(search,{key:"Enter"});
    await waitFor(()=>expect(moveMailMessages).toHaveBeenCalledWith("a",["m1"],"source","junk"));
  });
  it("filters only once IME composition ends, and leaves the arrows to the IME while composing", async () => {
    vi.mocked(listFolders).mockResolvedValue([source,target,folder("work",{name:"工作"})]);
    mount(<MoveToButton messages={[messages[0]]}/>);fireEvent.click(screen.getByRole("button",{name:"Move to folder"}));await screen.findByRole("option",{name:"工作"});
    const search=screen.getByRole("combobox",{name:"Destination"}) as HTMLInputElement;
    fireEvent.compositionStart(search);fireEvent.change(search,{target:{value:"gong"}});
    expect(search.value).toBe("gong");expect(screen.getAllByRole("option")).toHaveLength(3);expect(screen.queryByText("No folders match")).toBeNull();
    fireEvent.keyDown(search,{key:"ArrowDown",keyCode:229});fireEvent.keyDown(search,{key:"ArrowUp",isComposing:true});fireEvent.keyDown(search,{key:"Escape",isComposing:true});
    expect(screen.getAllByRole("option").some((o)=>o.getAttribute("aria-selected")==="true")).toBe(false);expect(search.value).toBe("gong");expect(screen.getByRole("dialog")).toBeTruthy();
    fireEvent.compositionEnd(search,{target:{value:"工作"}});
    const opts=screen.getAllByRole("option");expect(opts.map((o)=>o.textContent)).toEqual(["工作"]);expect(opts[0].getAttribute("aria-selected")).toBe("true");
  });
  it("keeps the highlight on the same folder when the folder list refreshes", async () => {
    vi.mocked(listFolders).mockResolvedValue([source,target,keep]);vi.mocked(moveMailMessages).mockResolvedValue({moved_ids:["m1"],failures:[]});
    mount(<MoveToButton messages={[messages[0]]}/>);fireEvent.click(screen.getByRole("button",{name:"Move to folder"}));await screen.findByRole("option",{name:"target"});
    const search=screen.getByRole("combobox",{name:"Destination"});fireEvent.keyDown(search,{key:"ArrowDown"});
    expect(screen.getByRole("option",{name:"keep"}).getAttribute("aria-selected")).toBe("true");
    act(()=>{client.setQueryData(["folders","a"],[folder("aaa"),source,target,keep]);});await screen.findByRole("option",{name:"aaa"});
    expect(screen.getByRole("option",{name:"keep"}).getAttribute("aria-selected")).toBe("true");
    fireEvent.keyDown(search,{key:"Enter"});
    await waitFor(()=>expect(moveMailMessages).toHaveBeenCalledWith("a",["m1"],"source","keep"));
  });
  // While a query is bolded, jsdom names an option "tar get"; match rows by their text instead.
  const row=(text: string)=>screen.getAllByRole("option").find((o)=>o.textContent===text);
  it("drops the highlight, rather than moving it to another match, when a refresh removes the highlighted folder", async () => {
    vi.mocked(listFolders).mockResolvedValue([source,target,keep,folder("tarp")]);vi.mocked(moveMailMessages).mockResolvedValue({moved_ids:["m1"],failures:[]});
    mount(<MoveToButton messages={[messages[0]]}/>);fireEvent.click(screen.getByRole("button",{name:"Move to folder"}));await screen.findByRole("option",{name:"tarp"});
    const search=screen.getByRole("combobox",{name:"Destination"});fireEvent.change(search,{target:{value:"tar"}});
    expect(row("target")?.getAttribute("aria-selected")).toBe("true");
    act(()=>{client.setQueryData(["folders","a"],[source,keep,folder("tarp")]);});await waitFor(()=>expect(row("target")).toBeUndefined());
    expect(row("tarp")?.getAttribute("aria-selected")).toBe("false");expect(search.getAttribute("aria-activedescendant")).toBeNull();
    fireEvent.keyDown(search,{key:"Enter"});expect(moveMailMessages).not.toHaveBeenCalled();
    // A fresh choice works again.
    fireEvent.keyDown(search,{key:"ArrowDown"});expect(row("tarp")?.getAttribute("aria-selected")).toBe("true");
  });
  it("drops an arrow-key highlight when a refresh makes that folder unusable", async () => {
    vi.mocked(listFolders).mockResolvedValue([source,target,keep]);vi.mocked(moveMailMessages).mockResolvedValue({moved_ids:["m1"],failures:[]});
    mount(<MoveToButton messages={[messages[0]]}/>);fireEvent.click(screen.getByRole("button",{name:"Move to folder"}));await screen.findByRole("option",{name:"target"});
    const search=screen.getByRole("combobox",{name:"Destination"});fireEvent.change(search,{target:{value:"e"}});
    expect(row("keep")?.getAttribute("aria-selected")).toBe("true");
    fireEvent.keyDown(search,{key:"ArrowDown"});expect(row("target")?.getAttribute("aria-selected")).toBe("true");
    act(()=>{client.setQueryData(["folders","a"],[source,folder("target",{remote_id:"__local_target__"}),keep]);});
    await waitFor(()=>expect(row("target (On this device)")?.getAttribute("aria-disabled")).toBe("true"));
    expect(screen.getAllByRole("option").some((o)=>o.getAttribute("aria-selected")==="true")).toBe(false);
    fireEvent.keyDown(search,{key:"Enter"});expect(moveMailMessages).not.toHaveBeenCalled();
  });
  it("Escape in the search box clears the text first, then closes the dialog", async () => {
    mount(<MoveToButton messages={[messages[0]]}/>);fireEvent.click(screen.getByRole("button",{name:"Move to folder"}));await screen.findByRole("option",{name:"target"});
    const search=screen.getByRole("combobox",{name:"Destination"}) as HTMLInputElement;search.focus();fireEvent.change(search,{target:{value:"tar"}});
    fireEvent.keyDown(search,{key:"Escape"});expect(search.value).toBe("");expect(screen.getAllByRole("option")).toHaveLength(2);expect(screen.getByRole("dialog")).toBeTruthy();
    fireEvent.keyDown(search,{key:"Escape"});expect(screen.queryByRole("dialog")).toBeNull();expect(moveMailMessages).not.toHaveBeenCalled();
  });
  it("focuses the search box on open and returns focus to the Move button on close", async () => {
    mount(<MoveToButton messages={[messages[0]]}/>);const trigger=screen.getByRole("button",{name:"Move to folder"});trigger.focus();fireEvent.click(trigger);
    await screen.findByRole("option",{name:"target"});const search=screen.getByRole("combobox",{name:"Destination"});expect(document.activeElement).toBe(search);
    // Pressing on a disabled row or the empty line must not move focus off the search box (default prevented).
    expect(fireEvent.mouseDown(screen.getByRole("option",{name:"source"}))).toBe(false);
    fireEvent.change(search,{target:{value:"zzz"}});expect(fireEvent.mouseDown(screen.getByText("No folders match"))).toBe(false);
    fireEvent.click(screen.getByRole("button",{name:"Cancel"}));
    expect(screen.queryByRole("dialog")).toBeNull();expect(document.activeElement).toBe(trigger);
  });
  it("does not invoke a move for drafts or mixed accounts", () => {
    const {rerender}=mount(<MoveToButton messages={[{...messages[0],is_draft:true}]}/>);expect((screen.getByRole("button") as HTMLButtonElement).disabled).toBe(true);
    rerender(<QueryClientProvider client={client}><MoveToButton messages={[messages[0],{...messages[1],account_id:"b"}]}/></QueryClientProvider>);expect((screen.getByRole("button") as HTMLButtonElement).disabled).toBe(true);expect(moveMailMessages).not.toHaveBeenCalled();
  });
  it("keeps selection unchanged on network failure", async () => {
    vi.mocked(moveMailMessages).mockRejectedValue(new Error("network unavailable"));mount(<MoveToButton messages={messages}/>);fireEvent.click(screen.getByRole("button",{name:"Move to folder"}));await screen.findByRole("option",{name:"target"});
    fireEvent.click(screen.getByRole("option",{name:"target"}));expect((await screen.findByRole("alert")).textContent).toContain("network unavailable");expect([...useMailStore.getState().selectedMessageIds]).toEqual(["m1","m2"]);
  });
});
