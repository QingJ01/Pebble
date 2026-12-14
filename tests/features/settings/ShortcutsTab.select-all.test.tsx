import { act, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import ShortcutsTab from "../../../src/features/settings/ShortcutsTab";
import { DEFAULT_BINDINGS, useShortcutStore } from "../../../src/stores/shortcut.store";

vi.mock("react-i18next", () => ({
  initReactI18next: {
    type: "3rdParty",
    init: vi.fn(),
  },
  useTranslation: () => ({
    t: (key: string, options?: string | Record<string, string>) => {
      if (typeof options === "string") return options;
      const template = options?.defaultValue;
      if (!template) return key;
      return template.replace(/\{\{(\w+)\}\}/g, (_, name: string) => options[name] ?? "");
    },
  }),
}));

describe("ShortcutsTab: Ctrl+A select all (#143)", () => {
  afterEach(() => {
    act(() => useShortcutStore.setState({ bindings: { ...DEFAULT_BINDINGS } }));
  });

  it("lists Ctrl+A under Mail list", () => {
    render(<ShortcutsTab />);

    expect(screen.getByText("Mail list")).toBeTruthy();
    expect(screen.getByText("Select all messages (in the mail list)")).toBeTruthy();
    expect(screen.queryByText(/^Off: your shortcut for/)).toBeNull();
  });

  it("says it is off while one of the user's shortcuts uses Ctrl+A", () => {
    useShortcutStore.setState({ bindings: { ...DEFAULT_BINDINGS, "archive-message": "Ctrl+A" } });
    render(<ShortcutsTab />);

    expect(screen.getByText(/^Off: your shortcut for .+ uses the same keys\.$/)).toBeTruthy();
  });
});
