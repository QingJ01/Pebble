import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import ToastContainer from "../../src/components/ToastContainer";
import { useToastStore } from "../../src/stores/toast.store";

vi.mock("react-i18next", async (importOriginal) => ({
  ...(await importOriginal<typeof import("react-i18next")>()),
  useTranslation: () => ({
    t: (key: string, fallback?: unknown) => (typeof fallback === "string" ? fallback : key),
  }),
}));

describe("ToastContainer", () => {
  afterEach(() => {
    act(() => useToastStore.getState().clearToasts());
  });

  it("shows a plain toast's kind in a badge beside one line", () => {
    render(<ToastContainer />);
    act(() => {
      useToastStore.getState().addToast({ type: "success", message: "Archived", action: { label: "Undo", onClick: () => {} } });
    });
    const toast = screen.getByText("Archived").closest(".toast") as HTMLElement;
    expect(toast.className).toContain("toast--success");
    expect(toast.classList.contains("toast--rich")).toBe(false);
    expect(toast.querySelector(".toast__icon svg")).not.toBeNull();
    expect(screen.getByRole("button", { name: "Undo" }).className).toContain("btn--secondary");
  });

  it("shows a titled toast with its picture in place of the badge", () => {
    const onClick = vi.fn();
    render(<ToastContainer />);
    act(() => {
      useToastStore.getState().addToast({
        type: "info",
        image: "/app-icon.png",
        title: "Pebble 0.4.0 is available",
        message: "You're on 0.3.0",
        duration: Infinity,
        action: { label: "Download", onClick },
      });
    });
    const toast = screen.getByText("Pebble 0.4.0 is available").closest(".toast") as HTMLElement;
    expect(toast.classList.contains("toast--rich")).toBe(true);
    expect(toast.querySelector("img.toast__image")?.getAttribute("src")).toBe("/app-icon.png");
    // The picture replaces the type icon.
    expect(toast.querySelector(".toast__icon")).toBeNull();
    expect(screen.getByText("You're on 0.3.0").className).toBe("toast__message");

    const download = screen.getByRole("button", { name: "Download" });
    expect(download.className).toContain("btn--secondary");
    fireEvent.click(download);
    expect(onClick).toHaveBeenCalledTimes(1);
  });
});
