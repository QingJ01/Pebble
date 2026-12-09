import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("react-i18next", () => ({
  initReactI18next: {
    type: "3rdParty",
    init: vi.fn(),
  },
}));

describe("UIStore reading pane toolbar preference (#144)", () => {
  beforeEach(() => {
    vi.resetModules();
    localStorage.clear();
  });

  it("shows every button by default", async () => {
    const { useUIStore } = await import("../../src/stores/ui.store");
    expect(useUIStore.getState().readerToolbarHidden).toEqual([]);
  });

  it("keeps known buttons in toolbar order and drops anything else", async () => {
    localStorage.setItem("pebble-reader-toolbar-hidden", JSON.stringify(["kanban", "reply", "bogus", 3, "forward", "kanban"]));
    const { useUIStore } = await import("../../src/stores/ui.store");
    expect(useUIStore.getState().readerToolbarHidden).toEqual(["forward", "kanban"]);
  });

  it.each(["not json", "{\"forward\":true}", "null"])("ignores a damaged value (%s)", async (raw) => {
    localStorage.setItem("pebble-reader-toolbar-hidden", raw);
    const { useUIStore } = await import("../../src/stores/ui.store");
    expect(useUIStore.getState().readerToolbarHidden).toEqual([]);
  });

  it("hiding twice or showing a shown button changes nothing", async () => {
    const { useUIStore } = await import("../../src/stores/ui.store");
    const { setReaderToolbarActionHidden } = useUIStore.getState();
    setReaderToolbarActionHidden("star", true);
    setReaderToolbarActionHidden("star", true);
    setReaderToolbarActionHidden("move", false);
    expect(useUIStore.getState().readerToolbarHidden).toEqual(["star"]);
    expect(localStorage.getItem("pebble-reader-toolbar-hidden")).toBe(JSON.stringify(["star"]));
  });
});
