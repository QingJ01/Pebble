import { describe, expect, it } from "vitest";
import { sanitizeComposeQuoteHtml, sanitizeHtml } from "../../src/lib/sanitizeHtml";

describe("sanitizeHtml", () => {
  it("preserves locally resolved PNG data URLs through both reader sanitization passes", () => {
    const source = '<img src="data:image/png;base64,cG5nLWZpeHR1cmU=" width="120" height="60">';
    expect(sanitizeHtml(sanitizeHtml(source))).toContain('src="data:image/png;base64,cG5nLWZpeHR1cmU="');
  });
  it("preserves safe inline email styles", () => {
    const sanitized = sanitizeHtml(
      '<p style="color: red; text-align: center; margin: 8px">Hello</p>',
    );

    expect(sanitized).toContain("style=");
    expect(sanitized).toContain("color:");
    expect(sanitized).toContain("text-align:");
  });

  it("keeps in-flow positions and drops ones that can lift content out", () => {
    expect(sanitizeHtml('<table><tr><td style="position: relative">a</td></tr></table>')).toContain("position: relative");
    expect(sanitizeHtml('<div style="position: absolute">a</div>')).not.toContain("position");
    expect(sanitizeHtml('<div style="position: fixed">a</div>')).not.toContain("position");
  });

  it("removes unsafe inline style content", () => {
    const sanitized = sanitizeHtml(
      '<p style="background-image: url(javascript:alert(1)); color: blue">Hello</p>',
    );

    expect(sanitized).not.toContain("javascript:");
    expect(sanitized).toContain("color:");
  });

  it("preserves safe background shorthand used by email buttons", () => {
    const sanitized = sanitizeHtml(
      '<a style="background: #f38020; color: #ffffff; border: 1px solid #f38020">Open dashboard</a>',
    );

    expect(sanitized).toContain("background:");
    expect(sanitized).toContain("#f38020");
    expect(sanitized).toContain("color:");
  });

  it("preserves safe border radius used by email cards", () => {
    const sanitized = sanitizeHtml(
      '<table style="border-radius:20px; background-color:#ffffff"><tbody><tr><td>Body</td></tr></tbody></table>',
    );

    expect(sanitized).toContain("border-radius:20px");
    expect(sanitized).toContain("background-color:#ffffff");
  });

  it("removes unsafe background shorthand urls", () => {
    const sanitized = sanitizeHtml(
      '<p style="background: url(https://evil.example/track); color: blue">Hello</p>',
    );

    expect(sanitized).not.toContain("evil.example");
    expect(sanitized).toContain("color:");
  });

  it("keeps zero-height email spacer image constraints", () => {
    const sanitized = sanitizeHtml(
      '<img src="https://example.com/spacer.png" width="600" height="1" style="display:block;max-height:0px;min-height:0px;min-width:600px;width:600px">',
    );

    expect(sanitized).toContain("max-height:0px");
    expect(sanitized).toContain("min-height:0px");
    expect(sanitized).toContain("min-width:600px");
    expect(sanitized).toContain('height="1"');
  });

  it("preserves hidden preheader clipping styles", () => {
    const sanitized = sanitizeHtml(
      '<div style="max-width:0px;max-height:0px;overflow:hidden;visibility:hidden;opacity:0">马凯，为您推荐 2 条新动态</div>',
    );

    expect(sanitized).toContain("max-width:0px");
    expect(sanitized).toContain("max-height:0px");
    expect(sanitized).toContain("overflow:hidden");
    expect(sanitized).toContain("visibility:hidden");
    expect(sanitized).toContain("opacity:0");
  });

  it("uses only body content from full html documents", () => {
    const sanitized = sanitizeHtml(
      "<html><head><title>Leaked subject</title><style>p{color:red}</style></head><body><p>Visible body</p></body></html>",
    );

    expect(sanitized).toContain("Visible body");
    expect(sanitized).not.toContain("Leaked subject");
    expect(sanitized).not.toContain("p{color:red}");
  });

  it("preserves backend-approved embedded style tags", () => {
    const sanitized = sanitizeHtml(
      '<style>.hero{color:red}</style><p class="hero">Visible body</p>',
    );

    expect(sanitized).toContain("<style>");
    expect(sanitized).toContain(".hero{color:red}");
    expect(sanitized).toContain('class="hero"');
  });

  it("preserves backend-approved stylesheet links", () => {
    const sanitized = sanitizeHtml(
      '<link rel="stylesheet" href="https://cdn.example.com/mail.css"><p>Visible body</p>',
    );

    expect(sanitized).toContain('rel="stylesheet"');
    expect(sanitized).toContain('href="https://cdn.example.com/mail.css"');
  });

  it("removes non-stylesheet link tags", () => {
    const sanitized = sanitizeHtml(
      '<link rel="preload" href="https://cdn.example.com/mail.css"><p>Visible body</p>',
    );

    expect(sanitized).not.toContain("<link");
    expect(sanitized).toContain("Visible body");
  });

  it("removes inline styles with escaped url tokens", () => {
    const sanitized = sanitizeHtml(
      `<p style="color: u\\72l('https://evil.example/track')">hello</p>`,
    );

    expect(sanitized).not.toContain("evil.example");
    expect(sanitized).not.toContain("u\\72l");
  });

  it("preserves safe link attributes for email body links", () => {
    const sanitized = sanitizeHtml(
      '<a href="https://example.com" target="_blank" rel="noopener noreferrer">https://example.com</a>',
    );

    expect(sanitized).toContain('href="https://example.com"');
    expect(sanitized).toContain('target="_blank"');
    expect(sanitized).toContain('rel="noopener noreferrer"');
  });

  it("normalizes existing email links to safe external navigation attributes", () => {
    const sanitized = sanitizeHtml(
      '<a href="mailto:support@example.com" target="_top" rel="opener">support@example.com</a>',
    );

    expect(sanitized).toContain('href="mailto:support@example.com"');
    expect(sanitized).toContain('target="_blank"');
    expect(sanitized).toContain('rel="noopener noreferrer"');
    expect(sanitized).not.toContain("_top");
    expect(sanitized).not.toContain('rel="opener"');
  });

  it("does not let SVG <style> children escape the sanitizer", () => {
    const sanitized = sanitizeHtml(
      '<svg><style><a>&lt;/style&gt;&lt;div style="position:fixed;inset:0"&gt;x&lt;/div&gt;</a></style></svg><p>ok</p>',
    );

    const template = document.createElement("template");
    template.innerHTML = sanitized;
    expect(template.content.querySelector("div")).toBeNull();
    expect(template.content.querySelector("svg")).toBeNull();
    expect(sanitized).not.toMatch(/<\/style\s*>\s*<div/i);
    expect(template.content.querySelector("p")?.textContent).toBe("ok");
  });

  it("escapes '<' inside extracted CSS text", () => {
    const sanitized = sanitizeHtml('<style>.a::after { content: "<b>"; }</style><p>ok</p>');

    expect(sanitized).toContain('<style>.a::after { content: "\\3c b>"; }</style>');
    expect(sanitized).not.toContain("<b>");
  });

  it("drops relative and protocol-relative link hrefs", () => {
    const sanitized = sanitizeHtml(
      '<a href="//evil.example">a</a><a href="/app/settings">b</a><a href="next.html">c</a><a href="https://ok.example/">d</a><a href="#top">e</a>',
    );
    const template = document.createElement("template");
    template.innerHTML = sanitized;
    const hrefs = Array.from(template.content.querySelectorAll("a")).map((a) => a.getAttribute("href"));

    expect(hrefs).toEqual([null, null, null, "https://ok.example/", "#top"]);
  });
});

describe("sanitizeComposeQuoteHtml", () => {
  it("neutralises positioning, z-index and app classes in light-DOM quotes", () => {
    const quote = sanitizeComposeQuoteHtml(
      '<svg><style><a>&lt;/style&gt;&lt;div style="position:fixed;inset:0;z-index:99999"&gt;x&lt;/div&gt;</a></style></svg>' +
        '<div class="fixed inset-0 z-50" id="root" style="position: sticky; top: 0; z-index: 2147483647; color: red">q</div>',
    );
    const template = document.createElement("template");
    template.innerHTML = quote;

    expect(quote).not.toMatch(/position|z-index|inset/i);
    expect(template.content.querySelector("[class]")).toBeNull();
    expect(template.content.querySelector("[id]")).toBeNull();
    expect(template.content.querySelector("style")).toBeNull();
    expect(quote).toContain("color: red");
  });
});
