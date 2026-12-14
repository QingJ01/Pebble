import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import AppearanceTab from "../../../src/features/settings/AppearanceTab";
import { useUIStore } from "../../../src/stores/ui.store";

vi.mock("react-i18next", () => ({
  initReactI18next: {
    type: "3rdParty",
    init: vi.fn(),
  },
  useTranslation: () => ({
    t: (key: string, fallback?: string) => fallback ?? key,
  }),
}));

vi.mock("../../../src/lib/backgroundImage", () => ({
  backgroundImageUrl: vi.fn((path: string) => `asset://${path}`),
  deleteBackgroundImage: vi.fn().mockResolvedValue(undefined),
  importBackgroundImage: vi.fn(),
}));

describe("AppearanceTab reading pane toolbar (#144)", () => {
  beforeEach(() => {
    localStorage.clear();
    useUIStore.setState({ backgroundImage: null, readerToolbarHidden: [] });
  });

  it("lists every optional button, ticked while shown", () => {
    render(<AppearanceTab />);

    for (const name of ["Reply all", "Forward", "Star", "Archive", "Move to folder", "Add to kanban"]) {
      expect((screen.getByRole("checkbox", { name }) as HTMLInputElement).checked).toBe(true);
    }
    // Reply and Delete can't be hidden.
    expect(screen.queryByRole("checkbox", { name: "Reply" })).toBeNull();
    expect(screen.queryByRole("checkbox", { name: "Delete" })).toBeNull();
  });

  it("hides and shows a button and remembers the choice", () => {
    render(<AppearanceTab />);

    fireEvent.click(screen.getByRole("checkbox", { name: "Add to kanban" }));
    fireEvent.click(screen.getByRole("checkbox", { name: "Forward" }));
    expect(useUIStore.getState().readerToolbarHidden).toEqual(["forward", "kanban"]);
    expect(JSON.parse(localStorage.getItem("pebble-reader-toolbar-hidden") ?? "null")).toEqual(["forward", "kanban"]);

    fireEvent.click(screen.getByRole("checkbox", { name: "Forward" }));
    expect(useUIStore.getState().readerToolbarHidden).toEqual(["kanban"]);
  });
});
