import { useRef, useLayoutEffect, useSyncExternalStore } from "react";
import { invoke } from "@tauri-apps/api/core";
import { openMailtoUrl } from "@/app/useMailtoOpen";
import type { PrivacyMode } from "@/lib/api";
import { sanitizeHtml } from "@/lib/sanitizeHtml";
import { darkenSimpleEmail, FORCE_DARK_MEDIA_SELECTOR } from "@/lib/emailDarkMode";
import { useUIStore } from "@/stores/ui.store";

/** The theme actually applied (`data-theme` on <html>), following system changes. */
function subscribeDocumentTheme(onChange: () => void) {
  const observer = new MutationObserver(onChange);
  observer.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
  return () => observer.disconnect();
}
const readDocumentTheme = () => document.documentElement.getAttribute("data-theme") === "dark";
function useDocumentIsDark() {
  return useSyncExternalStore(subscribeDocumentTheme, readDocumentTheme, () => false);
}

interface ShadowDomEmailProps {
  html: string;
  className?: string;
  /** The privacy mode `html` was rendered in. */
  privacyMode?: PrivacyMode;
}

function scrollToEmailFragment(root: ShadowRoot, fragment: string) {
  let id = fragment;
  try {
    id = decodeURIComponent(fragment);
  } catch {
    // Keep the raw fragment.
  }
  const target = Array.from(root.querySelectorAll<HTMLElement>("[id], a[name]")).find(
    (element) => element.id === id || element.getAttribute("name") === id,
  );
  target?.scrollIntoView?.({ block: "start" });
}

// The backend's plain-text wrapper: escaped text plus the links its linkifier
// adds, nothing else. Matching the whole body (not just the opening tag) keeps
// an HTML mail from borrowing the class to skip the light HTML-mail card.
const PLAIN_TEXT_RE =
  /^\s*<pre class="pebble-plain-text-email">(?:[^<]|<a href="[^"]*" target="_blank" rel="noopener noreferrer">[^<]*<\/a>)*<\/pre>\s*$/;

// The backend carries the source <body>'s class, style, dir and lang on a
// `<div class="pebble-email-body">` around the whole mail.
const BODY_WRAPPER_CLASS = "pebble-email-body";
const BODY_WRAPPER_ATTRIBUTES = ["class", "style", "dir", "lang"];

// Strict mode drops every <style> of the mail, so tables that collapse their
// borders in a head rule would show gaps between cells there.
const STRICT_MODE_TABLE_RULE = "table { border-collapse: collapse; }";

/**
 * Moves the backend's body wrapper onto the synthesized <body> and drops the
 * div, so `body.foo` / `body[dir=rtl]` rules, the body's inline style and the
 * full-height fallback below match as they would in a browser. Anything but a
 * lone wrapper (next to the mail's <style>/<link>) is left alone.
 */
function unwrapBackendBodyWrapper(mailBody: HTMLElement) {
  let wrapper: Element | null = null;
  for (const node of Array.from(mailBody.childNodes)) {
    if (node.nodeType === Node.TEXT_NODE && !node.textContent?.trim()) continue;
    if (node instanceof Element && (node.localName === "style" || node.localName === "link")) continue;
    if (wrapper || !(node instanceof Element) || node.localName !== "div") return;
    wrapper = node;
  }
  if (!wrapper?.classList.contains(BODY_WRAPPER_CLASS)) return;
  if (Array.from(wrapper.attributes).some((attr) => !BODY_WRAPPER_ATTRIBUTES.includes(attr.name))) return;

  wrapper.classList.remove(BODY_WRAPPER_CLASS);
  for (const name of BODY_WRAPPER_ATTRIBUTES) {
    const value = wrapper.getAttribute(name)?.trim();
    if (value) mailBody.setAttribute(name, value);
  }
  wrapper.replaceWith(...Array.from(wrapper.childNodes));
}

export function ShadowDomEmail({ html, className, privacyMode }: ShadowDomEmailProps) {
  const hostRef = useRef<HTMLDivElement>(null);
  const isDark = useDocumentIsDark();
  const htmlMailDarkMode = useUIStore((s) => s.htmlMailDarkMode);
  const darkMode = isDark ? htmlMailDarkMode : "off";
  const isStrict = privacyMode === "Strict";

  // The shadow body must be ready before paint; otherwise the reader can flash
  // from the fallback text into the sanitized HTML a frame later.
  useLayoutEffect(() => {
    if (!hostRef.current) return;
    const shadow = hostRef.current.shadowRoot
      || hostRef.current.attachShadow({ mode: "open" });

    const safeHtml = sanitizeHtml(html);
    // Plain-text mail arrives wrapped as <pre class="pebble-plain-text-email">;
    // it has no authored colors, so it follows the app theme instead of
    // sitting on the light HTML-mail card in dark mode.
    const isPlainText = PLAIN_TEXT_RE.test(safeHtml);
    shadow.innerHTML = `
      <style>
        :host {
          all: initial;
          display: block;
          /* Confine email CSS: position:fixed descendants resolve against this
             box and are clipped to it instead of overlaying the app UI. */
          position: relative;
          contain: layout paint;
          isolation: isolate;
          transform: translateZ(0);
          overflow: hidden;
          font-family: var(--font-sans, -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto,
            "PingFang SC", "Hiragino Sans GB", "Microsoft YaHei", "Noto Sans CJK SC", sans-serif);
          font-size: var(--font-md, 14px);
          line-height: var(--leading-relaxed, 1.65);
          color: var(--color-text-primary);
          background: transparent;
          word-break: break-word;
        }
        img { max-width: 100%; height: auto; }
        a[href] { color: var(--color-email-link); }
        .pebble-email-content {
          box-sizing: border-box;
          position: relative;
          contain: layout paint;
          isolation: isolate;
          display: var(--email-content-display);
          max-width: 100%;
          overflow-x: auto;
          padding: var(--email-content-padding, 0);
          border-radius: var(--email-content-radius, 0);
          color-scheme: var(--email-content-color-scheme);
          color: var(--email-content-color);
          background: var(--email-content-bg);
        }
        /* Dark theme, "darken simple mail": follows the app theme like
           plain text (dropped again if the mail turns out to be designed). */
        .pebble-email-content[data-dark-mode="auto"] {
          padding: 0;
          border-radius: 0;
          color-scheme: dark;
          color: var(--color-text-primary);
          background: transparent;
        }
        /* Dark theme, "always dark": invert the light card, then invert
           media back so photos and logos keep their colors. */
        .pebble-email-content[data-dark-mode="force"] {
          filter: invert(1) hue-rotate(180deg);
        }
        .pebble-email-content[data-dark-mode="force"] ${FORCE_DARK_MEDIA_SELECTOR} {
          filter: invert(1) hue-rotate(180deg);
        }
        .pebble-email-content[data-plain-text] {
          padding: 0;
          border-radius: 0;
          color-scheme: var(--app-color-scheme, light);
          color: var(--color-text-primary);
          background: transparent;
        }
        /* Zero specificity: replaces the UA's 8px body margin, loses to the mail's own. */
        :where(.pebble-email-content > body) { margin: 0; }
        .pebble-plain-text-email {
          margin: 0;
          font: inherit;
          line-height: inherit;
        }
        pre {
          white-space: pre-wrap;
          overflow-x: auto;
          scrollbar-color: var(--color-scrollbar-thumb) transparent;
          scrollbar-width: thin;
        }
        pre::-webkit-scrollbar {
          width: 10px;
          height: 10px;
        }
        pre::-webkit-scrollbar-thumb {
          border: 3px solid transparent;
          border-radius: var(--radius-full, 999px);
          background-clip: content-box;
          background-color: var(--color-scrollbar-thumb);
        }
        pre:hover::-webkit-scrollbar-thumb {
          background-color: var(--color-scrollbar-thumb-hover);
        }
        ${isStrict ? STRICT_MODE_TABLE_RULE : ""}
        .pebble-email-content > body > table[height="100%"],
        .pebble-email-content > body > div[height="100%"],
        .pebble-email-content > body > center[height="100%"],
        .pebble-email-content > body > table[style*="height:100%" i],
        .pebble-email-content > body > table[style*="height: 100%" i],
        .pebble-email-content > body > table[style*="height:100vh" i],
        .pebble-email-content > body > table[style*="height: 100vh" i],
        .pebble-email-content > body > div[style*="height:100%" i],
        .pebble-email-content > body > div[style*="height: 100%" i],
        .pebble-email-content > body > div[style*="height:100vh" i],
        .pebble-email-content > body > div[style*="height: 100vh" i],
        .pebble-email-content > body > center[style*="height:100%" i],
        .pebble-email-content > body > center[style*="height: 100%" i],
        .pebble-email-content > body > center[style*="height:100vh" i],
        .pebble-email-content > body > center[style*="height: 100vh" i] {
          height: auto !important;
          min-height: 0 !important;
        }
        td, th { word-break: normal; overflow-wrap: normal; }
        body, div { word-wrap: break-word; overflow-wrap: break-word; }
        .blocked-image {
          display: inline-block;
          padding: var(--space-1) var(--space-3);
          font-size: var(--font-sm, 12px);
          /* Derived from the surrounding text color so it reads on both the
             light HTML-mail card and themed plain-text content. */
          color: color-mix(in srgb, currentColor 62%, transparent);
          background: color-mix(in srgb, currentColor 6%, transparent);
          border: 1px dashed color-mix(in srgb, currentColor 32%, transparent);
          border-radius: var(--radius-sm, 4px);
          text-align: center;
          max-width: 100%;
          box-sizing: border-box;
        }
      </style>
      <div class="pebble-email-content"${isPlainText ? " data-plain-text" : darkMode !== "off" ? ` data-dark-mode="${darkMode}"` : ""}></div>
    `;
    const content = shadow.querySelector<HTMLElement>(".pebble-email-content")!;
    // The mail goes in a real <body> inside Pebble's card, so its own
    // `body { … }` rules (fonts, sizes, padding) apply as in a browser without
    // reaching the card. The parser drops a <body> tag in a fragment, hence
    // createElement.
    const mailBody = document.createElement("body");
    mailBody.innerHTML = safeHtml;
    unwrapBackendBodyWrapper(mailBody);
    content.append(mailBody);
    if (!isPlainText && darkMode === "auto" && !darkenSimpleEmail(content)) {
      content.removeAttribute("data-dark-mode");
    }

    const handleClick = (event: Event) => {
      const target = event.target;
      if (!(target instanceof Element)) return;

      const anchor = target.closest<HTMLAnchorElement>("a");
      if (!anchor) return;

      // Never let an email link navigate the app window: every anchor click is
      // handled here, and only absolute http(s) and mailto links go anywhere.
      event.preventDefault();
      const href = anchor.getAttribute("href")?.trim();
      if (!href) return;

      if (/^mailto:/i.test(href)) {
        void openMailtoUrl(href);
        return;
      }

      if (/^https?:\/\/[^/\\]/i.test(href)) {
        void invoke("open_external_url", { url: href })
          .catch((err) => console.warn("Failed to open email body link", err));
        return;
      }

      if (href.startsWith("#") && href.length > 1) {
        scrollToEmailFragment(shadow, href.slice(1));
      }
    };

    shadow.addEventListener("click", handleClick);
    return () => {
      shadow.removeEventListener("click", handleClick);
    };
  }, [html, darkMode, isStrict]);

  return <div ref={hostRef} className={className} />;
}
