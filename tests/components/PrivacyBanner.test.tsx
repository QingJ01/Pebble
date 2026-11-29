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
  it("offers only Trust sender when only trackers are blocked", () => {
    const onTrustSender = vi.fn();
    render(<PrivacyBanner rendered={rendered(1, 0)} onLoadImages={vi.fn()} onTrustSender={onTrustSender} />);

    // Trusting images changes nothing here; trusting the sender lets its trackers through.
    const buttons = screen.getAllByRole("button");
    expect(buttons).toHaveLength(1);
    fireEvent.click(screen.getByRole("button", { name: "Trust sender" }));
    expect(onTrustSender).toHaveBeenCalledWith("all");
    expect(buttons[0].getAttribute("title")).toBe("Always load images and allow tracking from this sender");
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
