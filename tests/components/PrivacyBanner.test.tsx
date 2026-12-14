import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { RenderedHtml } from "../../src/lib/api";
import PrivacyBanner from "../../src/components/PrivacyBanner";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, fallback?: string | Record<string, unknown>) =>
      typeof fallback === "string" ? fallback : key,
  }),
}));

function rendered(trackers: number, images: number): RenderedHtml {
  return {
    html: "",
    trackers_blocked: Array.from({ length: trackers }, () => ({ domain: "t.example.com", tracker_type: "pixel" })),
    images_blocked: images,
  };
}

describe("PrivacyBanner", () => {
  it("offers only to allow tracking when only trackers are blocked", () => {
    const onTrustSender = vi.fn();
    render(<PrivacyBanner rendered={rendered(1, 0)} onLoadImages={vi.fn()} onTrustSender={onTrustSender} />);

    // Trusting images changes nothing here; trusting the sender lets its trackers through.
    const buttons = screen.getAllByRole("button");
    expect(buttons).toHaveLength(1);
    const allow = screen.getByRole("button", { name: "Allow tracking from this sender" });
    fireEvent.click(allow);
    expect(onTrustSender).toHaveBeenCalledWith("all");
    // The consequence is announced, not only shown on hover.
    expect(allow.getAttribute("aria-describedby")).toBeTruthy();
    expect(document.getElementById(allow.getAttribute("aria-describedby")!)?.textContent)
      .toBe("Always load images and allow tracking from this sender");
  });

  it("offers no trust for mail without a sender address", () => {
    const { rerender } = render(
      <PrivacyBanner rendered={rendered(1, 0)} onLoadImages={vi.fn()} onTrustSender={vi.fn()} canTrust={false} />,
    );
    expect(screen.queryByRole("button")).toBeNull();
    rerender(<PrivacyBanner rendered={rendered(1, 2)} onLoadImages={vi.fn()} onTrustSender={vi.fn()} canTrust={false} />);
    expect(screen.getAllByRole("button").map((b) => b.textContent)).toEqual(["privacy.loadImages"]);
  });

  it("offers load and trust actions when images are blocked", () => {
    const onTrustSender = vi.fn();
    render(<PrivacyBanner rendered={rendered(1, 2)} onLoadImages={vi.fn()} onTrustSender={onTrustSender} />);

    fireEvent.click(screen.getByRole("button", { name: "Trust sender" }));
    expect(onTrustSender).toHaveBeenCalledWith("all");
    expect(screen.getByRole("button", { name: "Trust images" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "privacy.loadImages" })).toBeTruthy();
  });

  it("renders nothing when nothing is blocked", () => {
    const { container } = render(
      <PrivacyBanner rendered={rendered(0, 0)} onLoadImages={vi.fn()} onTrustSender={vi.fn()} />,
    );
    expect(container.firstChild).toBeNull();
  });
});
