import { fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ShadowDomEmail } from "@/components/ShadowDomEmail";
import type { PrivacyMode } from "@/lib/api";

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  openMailtoUrl: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: mocks.invoke,
}));

vi.mock("@/app/useMailtoOpen", () => ({
  openMailtoUrl: mocks.openMailtoUrl,
}));

describe("ShadowDomEmail", () => {
  afterEach(() => {
    document.documentElement.removeAttribute("data-theme");
  });

  beforeEach(() => {
    mocks.invoke.mockReset();
    mocks.openMailtoUrl.mockReset();
    mocks.invoke.mockResolvedValue(undefined);
    mocks.openMailtoUrl.mockResolvedValue(true);
  });

  it("uses app theme variables instead of hardcoded light text styles", async () => {
    document.documentElement.setAttribute("data-theme", "dark");

    const { container } = render(<ShadowDomEmail html="<p>Hello</p>" />);
    const host = container.firstChild as HTMLDivElement | null;

    await waitFor(() => {
      expect(host?.shadowRoot).not.toBeNull();
    });

    const shadowMarkup = host!.shadowRoot!.innerHTML;
    expect(shadowMarkup).toContain("var(--color-text-primary)");
    expect(shadowMarkup).toContain("a[href] { color: var(--color-email-link); }");
    expect(shadowMarkup).not.toContain("color: #1a1a1a");
  });

  it("themes horizontal overflow inside email content", async () => {
    const { container } = render(<ShadowDomEmail html="<pre>long code line</pre>" />);
    const host = container.firstChild as HTMLDivElement | null;

    await waitFor(() => {
      expect(host?.shadowRoot).not.toBeNull();
    });

    const shadowMarkup = host!.shadowRoot!.innerHTML;
    expect(shadowMarkup).toContain("scrollbar-width: thin");
    expect(shadowMarkup).toContain("::-webkit-scrollbar-thumb");
  });

  it("keeps light-authored email html readable in dark theme", async () => {
    document.documentElement.setAttribute("data-theme", "dark");

    const { container } = render(
      <ShadowDomEmail html={'<div style="color: #000000">Dark inline text</div>'} />,
    );
    const host = container.firstChild as HTMLDivElement | null;

    await waitFor(() => {
      expect(host?.shadowRoot).not.toBeNull();
    });

    const shadowMarkup = host!.shadowRoot!.innerHTML;
    expect(shadowMarkup).toContain('class="pebble-email-content"');
    expect(shadowMarkup).not.toContain(":host-context");
    expect(shadowMarkup).toContain("color-scheme: var(--email-content-color-scheme)");
    expect(shadowMarkup).toContain("background: var(--email-content-bg)");
    expect(shadowMarkup).toContain("color: var(--email-content-color)");
    expect(shadowMarkup).toContain("display: var(--email-content-display)");
  });

  it("renders mail into a body element so the mail's body rules apply", async () => {
    const { container } = render(<ShadowDomEmail html={"<style>body { font-family: Inter }</style><p>Hi</p>"} />);
    const host = container.firstChild as HTMLDivElement | null;

    await waitFor(() => {
      expect(host?.shadowRoot?.querySelector(".pebble-email-content > body > p")).not.toBeNull();
    });
  });

  it("preserves sender-authored link and button colors", () => {
    const { container } = render(
      <ShadowDomEmail html={'<a href="https://example.com" style="color: blue">Link</a><a href="https://example.com" style="background: blue; color: white"><span style="color: white">Button</span></a>'} />,
    );
    const shadow = (container.firstChild as HTMLDivElement).shadowRoot!;
    const anchors = shadow.querySelectorAll("a");

    expect(anchors[0].style.color).toBe("blue");
    expect(anchors[1].style.background).toBe("blue");
    expect(anchors[1].style.color).toBe("white");
    expect(anchors[1].querySelector("span")!.style.color).toBe("white");
  });

  it("prevents full-height email wrappers from painting a gray viewport canvas", async () => {
    const html = `
      <table height="100%" style="height: 100%; background: #f1f1f1">
        <tbody><tr><td>Cloudflare content</td></tr></tbody>
      </table>
    `;

    const { container } = render(<ShadowDomEmail html={html} />);
    const host = container.firstChild as HTMLDivElement | null;

    await waitFor(() => {
      expect(host?.shadowRoot?.querySelector(".pebble-email-content")).not.toBeNull();
    });

    const shadowMarkup = host!.shadowRoot!.innerHTML;
    expect(shadowMarkup).toContain('.pebble-email-content > body > table[height="100%"]');
    expect(shadowMarkup).toContain('style="height: 100%; background: #f1f1f1"');
    expect(shadowMarkup).toContain("height: auto !important");
    expect(shadowMarkup).toContain("min-height: 0 !important");
  });

  // Markup as the backend's wrap_body_fragment emits it for a source <body>
  // (or <html>) with class, style, dir or lang.
  const renderShadow = async (html: string) => {
    const { container } = render(<ShadowDomEmail html={html} />);
    const host = container.firstChild as HTMLDivElement | null;
    await waitFor(() => {
      expect(host?.shadowRoot?.querySelector(".pebble-email-content > body")).not.toBeNull();
    });
    const shadow = host!.shadowRoot!;
    return { shadow, body: shadow.querySelector<HTMLElement>(".pebble-email-content > body")! };
  };

  it("unwraps the backend body wrapper so the full-height fallback still matches", async () => {
    const { shadow, body } = await renderShadow(
      '<div class="pebble-email-body" lang="en"><table height="100%" style="height:100vh; background:#f1f1f1"><tbody><tr><td>Full height</td></tr></tbody></table></div>',
    );

    const table = shadow.querySelector("table")!;
    expect(table.parentElement).toBe(body);
    expect(table.matches('.pebble-email-content > body > table[height="100%"]')).toBe(true);
    expect(table.matches('.pebble-email-content > body > table[style*="height:100vh" i]')).toBe(true);
    expect(shadow.querySelector(".pebble-email-body")).toBeNull();
    expect(body.getAttribute("lang")).toBe("en");
  });

  it("moves the source body's class, style, dir and lang onto the mail body", async () => {
    const { shadow, body } = await renderShadow(
      '<style>body.promo[dir=rtl] { padding: 24px; }</style><div class="pebble-email-body promo wide" style="padding:0" dir="rtl" lang="ar"><p>مرحبا</p></div>',
    );

    expect(body.getAttribute("class")).toBe("promo wide");
    expect(body.getAttribute("lang")).toBe("ar");
    expect(body.getAttribute("dir")).toBe("rtl");
    expect(body.getAttribute("style")).toBe("padding:0");
    expect(body.matches(".pebble-email-content > body.promo[dir=rtl]")).toBe(true);
    expect(shadow.querySelector("p")!.parentElement).toBe(body);
    expect(body.querySelector("style")?.textContent).toContain("body.promo");
    expect(shadow.querySelector(".pebble-email-body")).toBeNull();
  });

  it("still applies a source body that has only a style or only a class", async () => {
    const styled = await renderShadow(
      '<div class="pebble-email-body" style="padding:48px 0; background-color:#e6e9ed"><table style="background-color:#ffffff"><tbody><tr><td>Card</td></tr></tbody></table></div>',
    );
    expect(styled.body.getAttribute("style")).toBe("padding:48px 0; background-color:#e6e9ed");
    expect(styled.body.hasAttribute("class")).toBe(false);
    expect(styled.shadow.querySelector("table")!.parentElement).toBe(styled.body);

    const classed = await renderShadow('<div class="pebble-email-body promo"><p>Hi</p></div>');
    expect(classed.body.getAttribute("class")).toBe("promo");
    expect(classed.body.hasAttribute("style")).toBe(false);
    expect(classed.shadow.querySelector("p")!.parentElement).toBe(classed.body);
  });

  it("leaves mail-authored wrapper look-alikes in place", async () => {
    const withId = await renderShadow('<div class="pebble-email-body" id="intro"><p>Hi</p></div>');
    expect(withId.shadow.querySelector("#intro")!.parentElement).toBe(withId.body);
    expect(withId.body.hasAttribute("class")).toBe(false);

    const withSibling = await renderShadow('<div class="pebble-email-body" style="color:red"><p>a</p></div><p>b</p>');
    expect(withSibling.shadow.querySelector(".pebble-email-body")!.parentElement).toBe(withSibling.body);
    expect(withSibling.body.hasAttribute("style")).toBe(false);
  });

  it("collapses table borders only in Strict mode, which drops the mail's <style>", async () => {
    const baseStyleFor = async (privacyMode?: PrivacyMode) => {
      const { container, unmount } = render(
        <ShadowDomEmail html="<table><tbody><tr><td>a</td><td>b</td></tr></tbody></table>" privacyMode={privacyMode} />,
      );
      const host = container.firstChild as HTMLDivElement | null;
      await waitFor(() => expect(host?.shadowRoot?.querySelector("table")).not.toBeNull());
      const baseStyle = host!.shadowRoot!.querySelector("style")!.textContent ?? "";
      unmount();
      return baseStyle;
    };

    expect(await baseStyleFor("Strict")).toContain("table { border-collapse: collapse; }");
    expect(await baseStyleFor("LoadOnce")).not.toContain("border-collapse");
    expect(await baseStyleFor("Off")).not.toContain("border-collapse");
    expect(await baseStyleFor({ TrustSender: "a@example.com" })).not.toContain("border-collapse");
    expect(await baseStyleFor()).not.toContain("border-collapse");
  });

  it("renders approved email CSS inside the shadow content", async () => {
    const html = `
      <style>.hero { color: red; }</style>
      <link rel="stylesheet" href="https://cdn.example.com/mail.css">
      <p class="hero">Styled body</p>
    `;

    const { container } = render(<ShadowDomEmail html={html} />);
    const host = container.firstChild as HTMLDivElement | null;

    await waitFor(() => {
      expect(host?.shadowRoot?.querySelector(".pebble-email-content")).not.toBeNull();
    });

    const content = host!.shadowRoot!.querySelector(".pebble-email-content")!;
    expect(content.querySelector("style")?.textContent).toContain(".hero");
    expect(content.querySelector("link")?.getAttribute("href")).toBe("https://cdn.example.com/mail.css");
    expect(content.querySelector(".hero")?.textContent).toBe("Styled body");
  });

  it("opens http and https links through the external URL command", async () => {
    const { container } = render(
      <ShadowDomEmail html={'<a href="http://pebble.byebug.cn/">Pebble</a>'} />,
    );
    const host = container.firstChild as HTMLDivElement | null;

    await waitFor(() => {
      expect(host?.shadowRoot?.querySelector("a")).not.toBeNull();
    });

    fireEvent.click(host!.shadowRoot!.querySelector("a")!);

    expect(mocks.invoke).toHaveBeenCalledWith("open_external_url", {
      url: "http://pebble.byebug.cn/",
    });
  });

  it("opens mailto links through the compose mailto handler", async () => {
    const { container } = render(
      <ShadowDomEmail html={'<a href="mailto:qingj1314@163.com">qingj1314@163.com</a>'} />,
    );
    const host = container.firstChild as HTMLDivElement | null;

    await waitFor(() => {
      expect(host?.shadowRoot?.querySelector("a")).not.toBeNull();
    });

    fireEvent.click(host!.shadowRoot!.querySelector("a")!);

    expect(mocks.openMailtoUrl).toHaveBeenCalledWith("mailto:qingj1314@163.com");
    expect(mocks.invoke).not.toHaveBeenCalled();
  });

  it("drops relative and protocol-relative hrefs from rendered links", async () => {
    const { container } = render(
      <ShadowDomEmail html={'<a href="//evil.example/x">a</a><a href="/settings">b</a><a href="javascript:alert(1)">c</a>'} />,
    );
    const host = container.firstChild as HTMLDivElement | null;

    await waitFor(() => {
      expect(host?.shadowRoot?.querySelectorAll("a").length).toBe(3);
    });

    host!.shadowRoot!.querySelectorAll("a").forEach((anchor) => {
      expect(anchor.hasAttribute("href")).toBe(false);
    });
  });

  it("prevents default navigation for every anchor click, including protocol-relative links", async () => {
    const { container } = render(<ShadowDomEmail html="<p>Body</p>" />);
    const host = container.firstChild as HTMLDivElement | null;

    await waitFor(() => {
      expect(host?.shadowRoot?.querySelector(".pebble-email-content")).not.toBeNull();
    });

    const content = host!.shadowRoot!.querySelector(".pebble-email-content")!;
    for (const href of ["//evil.example/x", "/relative", "https:///evil.example", "tel:123", ""]) {
      const anchor = document.createElement("a");
      if (href) anchor.setAttribute("href", href);
      anchor.innerHTML = "<span>link</span>";
      content.appendChild(anchor);

      const notPrevented = fireEvent.click(anchor.querySelector("span")!);
      expect(notPrevented).toBe(false);
    }

    expect(mocks.invoke).not.toHaveBeenCalled();
    expect(mocks.openMailtoUrl).not.toHaveBeenCalled();
  });

  it("confines email CSS so fixed-position overlays cannot cover the app", async () => {
    const { container } = render(
      <ShadowDomEmail html={'<style>.x { position: fixed; inset: 0; z-index: 2147483647; }</style><div class="x">overlay</div>'} />,
    );
    const host = container.firstChild as HTMLDivElement | null;

    await waitFor(() => {
      expect(host?.shadowRoot?.querySelector(".x")).not.toBeNull();
    });

    const baseStyle = host!.shadowRoot!.querySelector("style")!.textContent ?? "";
    const hostRule = baseStyle.match(/:host\s*\{([^}]+)\}/)![1];
    expect(hostRule).toContain("contain: layout paint");
    expect(hostRule).toContain("transform: translateZ(0)");
    expect(hostRule).toContain("overflow: hidden");
    const contentRule = baseStyle.match(/\.pebble-email-content\s*\{([^}]+)\}/)![1];
    expect(contentRule).toContain("contain: layout paint");
  });
  it("marks only the backend's plain-text wrapper as plain text", async () => {
    const plain = '<pre class="pebble-plain-text-email">Hi &lt;you&gt; see <a href="https://example.com" target="_blank" rel="noopener noreferrer">https://example.com</a></pre>';
    const spoof = '<pre class="pebble-plain-text-email"><span style="color:#111">dark text</span></pre>';

    const contentOf = async (html: string) => {
      const { container, unmount } = render(<ShadowDomEmail html={html} />);
      const host = container.firstChild as HTMLDivElement | null;
      await waitFor(() => expect(host?.shadowRoot).not.toBeNull());
      const hasFlag = host!.shadowRoot!.querySelector(".pebble-email-content")!.hasAttribute("data-plain-text");
      unmount();
      return hasFlag;
    };

    expect(await contentOf(plain)).toBe(true);
    expect(await contentOf(spoof)).toBe(false);
  });
});
