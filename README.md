<p align="center">
  <img src="src/assets/app-icon.png" alt="Pebble logo" width="120">
</p>

<h1 align="center">Pebble</h1>

<p align="center">
  A local-first desktop email client for people who want a calmer, more private inbox.
</p>

<p align="center">
  <a href="README.zh-CN.md">简体中文</a>
  ·
  <a href="https://github.com/QingJ01/Pebble/releases">Releases</a>
  ·
  <a href="CHANGELOG.md">Changelog</a>
  ·
  <a href="LICENSE">License</a>
</p>

<p align="center">
  <a href="https://github.com/QingJ01/Pebble/releases"><img src="https://img.shields.io/github/v/release/QingJ01/Pebble?style=flat-square&color=d4714e" alt="Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue?style=flat-square" alt="License"></a>
  <a href="https://github.com/QingJ01/Pebble/actions"><img src="https://img.shields.io/github/actions/workflow/status/QingJ01/Pebble/ci.yml?style=flat-square&label=build" alt="Build"></a>
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-lightgrey?style=flat-square" alt="Platform">
</p>

<p align="center">
  <a href="https://trendshift.io/repositories/109712" target="_blank" rel="noopener noreferrer"><img src="https://img.shields.io/badge/Trendshift-%2312%20daily%20%C2%B7%20Oct%202026-d4714e?style=flat-square" alt="Trendshift: #12 daily, October 2026"></a>
</p>

<p align="center">
  <img src="site/screenshots/inbox.png" alt="Pebble's unified inbox with three accounts, account filter chips and a message open in the reader">
</p>

## Overview

Pebble is a desktop mail client built with Rust, Tauri and React. Your mail, search index, attachments, rules and settings stay on your device; nothing is sent anywhere except to the mail servers and services you set up.

- **One inbox for every account.** Gmail, Outlook, IMAP and POP3 side by side, with each account's colour and initial on every row.
- **Quiet by default.** Remote images and trackers are blocked until you allow them, per message or per sender.
- **Mail as a to-do list.** Snooze, rules, a Kanban board and undoable actions work together.
- **Fast on big mailboxes.** Cursor-paged lists, streamed first syncs and a local full-text index.
- **A built-in assistant, with AI when you turn it on.** Pebble keeps track of follow-ups, deadlines and mail waiting on you, right on your device. Connect a local or cloud model to chat about your mail, or let AI apps such as Claude Desktop read it over MCP, each one approved by you.

> Sample data in the screenshots is made up.

## Features

### Reading and organizing

- Unified inbox across accounts, with filter chips to narrow it to one account and unread counts per account.
- Message and conversation views; conversations keep each account's copies apart.
- **Show unread only** filter for the message and conversation lists.
- Archive, delete, mark as spam, star and mark read, one at a time or in batches, each with **Undo**.
- Create and rename folders, move messages with **Move to folder** or by **dragging them onto a folder** in the sidebar. Gmail labels are kept.
- Snooze messages until later, and a Kanban board (To do, Waiting, Done) for mail you need to act on.
- Rules that label, move, mark read, archive or file messages to the board as they arrive.
- Full-text search with filters for sender, recipient, subject, date range, attachments and folder.
- Right-click menu on message rows; keyboard shortcuts for everything common.

### Writing

- Compose in rich text, Markdown or HTML source; drafts keep recipients, Bcc and attachments, and reply quotes sit inside the editor.
- **Undo Send** and **scheduled sending**. Queued mail is encrypted on disk and survives restarts.
- Recipient autocomplete from your address book and recent correspondents.
- `mailto:` links from other apps open a new message; on Windows, Pebble can register as the default mail app (Settings → General).

### Assistant and notifications

- An **Assistant** view in the sidebar where Pebble speaks up on its own: a daily briefing, mail that seems to be waiting for your reply, follow-ups that got no answer, and deadlines found in Chinese and English mail, with one reminder before they're due. Answer with quick replies such as **Reply**, **Remind me tomorrow** or **Stop following**.
- Follow a thread with the bell in the reader, or turn on "remind me if there's no reply in N days" when sending: Pebble tells you when they reply, or reminds you when they don't.
- **Smart notifications** (Settings → Notifications): All new mail, Smart or Important only, for all accounts or per account. Smart notifies for people you've written to, replies to your mail, followed threads and VIPs; newsletters and unknown senders wait in the digest.
- Quiet hours, VIPs and muted senders, and a log that says why each message did or didn't notify.
- All of this runs on your device and needs no AI model.

### AI (optional)

- **Bring your own model.** Set up each AI service once in Settings → AI & Translation: any OpenAI-compatible endpoint, including local models in Ollama or LM Studio, or **Continue with ChatGPT** to use your ChatGPT Plus or Pro plan. The assistant and LLM translation each pick a connection and a model.
- **Chat about your mail.** Ask the assistant to find mail, summarise a thread or draft a reply; **Ask Pebble about this** in the reader asks about the open message. It can search and read mail and propose drafts that you review in the composer, but it can't send, delete, move or forward mail. The conversation is stored encrypted.
- **AI help with notifications**, turned on per account: for mail the rules leave to your notification mode, the model decides whether it notifies you or waits in the digest. It can never hide mail, and when the model is slow or unavailable the rules decide. Corrections you make in the digest or the log are used as examples.
- **AI summaries**: one line on what each mail is about on the assistant's mail cards, and an optional short summary at the top of the daily briefing.

See [AI and MCP](#ai-and-mcp) for setup and for exactly what each feature sends.

### MCP server

- Turn on **Let MCP clients use Pebble** in Settings → Connections (off by default), and AI apps on this computer that support MCP, such as Claude Desktop and Cursor, can search and read your mail through Pebble.
- Every app has to be approved in Pebble and gets only the accounts and the access level you choose, from search only to full text with draft proposals. Change or revoke access at any time.
- MCP clients can never send, forward, move or delete mail, or open attachments. Drafts they propose wait in the assistant until you open them in the composer.
- Calls are rate-limited, and an audit log keeps the type and outcome of each request, never mail content.

### Privacy and local-first

- SQLite database, Tantivy search index and attachments stored in your profile folder.
- Remote images and tracking pixels blocked by default, with one-click **Load images**, **Trust images** or **Trust sender**.
- HTML mail is sanitized and its CSS confined to the message area.
- Passwords and OAuth tokens encrypted with a per-device key and never handed to the interface.
- No telemetry. Network access is limited to mail sync, the optional translation, AI model, proxy and WebDAV backup features you configure, and a daily check of GitHub for new releases (Settings → About, can be turned off).

### Comfort

- Light, dark and system themes, an optional wallpaper, and a choice for **HTML mail in the dark theme**: keep the sender's light design, darken simple mail, or darken everything.
- Grouped-by-account or classic sidebar; narrow windows switch to a compact rail.
- Built-in translation with DeepL, DeepLX, a generic translation API or an AI model, and a bilingual reading view.
- Image and PDF attachment preview, and Save all.
- English and Simplified Chinese interface.
- Tray mode keeps mail syncing while the window is closed; optional start hidden in the tray.

### Accounts, backup and data

- Gmail and Outlook sign-in with OAuth; IMAP/SMTP and POP3 for everything else.
- **Server settings fill in automatically** for about 30 common providers (Outlook, iCloud, Yahoo, QQ, NetEase 163/126, 139, Sina, Aliyun and more) as soon as you type the address.
- Per-account sync range, HTTP proxy, and an option for self-signed certificates on self-hosted servers.
- Local address book with favourites, notes and vCard (`.vcf`) import/export.
- Local mail archive with EML and mbox import/export.
- Encrypted backup of settings, rules, contacts and Kanban cards to a file or to WebDAV, optionally on a schedule.

## Screenshots

<table>
  <tr>
    <td><img src="site/screenshots/threads.png" alt="Conversation view"><br><b>Conversations</b></td>
    <td><img src="site/screenshots/kanban.png" alt="Kanban board"><br><b>Kanban board</b></td>
  </tr>
  <tr>
    <td><img src="site/screenshots/dark.png" alt="Dark theme with HTML mail darkened and trackers blocked"><br><b>Dark theme</b></td>
    <td><img src="site/screenshots/settings.png" alt="Appearance settings"><br><b>Settings</b></td>
  </tr>
</table>

## Install

Download the latest build from [Releases](https://github.com/QingJ01/Pebble/releases):

| Platform | File |
| --- | --- |
| Windows | `Pebble_<version>_x64-setup.exe` (installer) or `Pebble_<version>_x64-portable.zip` (unzip and run `Pebble.exe`) |
| macOS (Apple silicon) | `Pebble_<version>_aarch64-arm64.dmg` |
| macOS (Intel) | `Pebble_<version>_x64-x64.dmg` |
| Linux | `pebble-mail_<version>_amd64.AppImage`, `pebble-mail_<version>_amd64.deb`, `pebble-mail-<version>-1.x86_64.rpm` |

Each file has a matching `.sha256` checksum.

macOS builds are not signed. After copying Pebble to `/Applications`, run this once before opening it:

```bash
sudo xattr -cr /Applications/Pebble.app
```

On Arch Linux, Pebble is in the AUR as `pebble-bin`:

```bash
yay -S pebble-bin
```

On Fedora and other rpm-based distributions, older releases were packaged as `pebble`, a name Fedora also uses for Let's Encrypt's ACME test server, so `dnf upgrade` could replace Pebble with it ([#114](https://github.com/QingJ01/Pebble/issues/114)). The package is now `pebble-mail`. To switch, install the new rpm; your mail and settings are kept:

```bash
sudo dnf install ./pebble-mail-<version>-1.x86_64.rpm
```

Then check what the installed `pebble` package is, if there is one:

```bash
rpm -qi pebble
```

Remove it with `sudo dnf remove pebble` only if it's the old Pebble mail client, whose `Version` starts with `0.` (for example `0.2.1`). If it's Let's Encrypt's ACME test server, or you're not sure, leave it installed; it doesn't get in the way of `pebble-mail`.

If Pebble was pinned to your dock or taskbar, pin it again after switching. If it was your default mail app, Pebble moves that setting to the new package the next time it starts after the old package is gone.

### Adding an account

- **Gmail / Outlook:** use the sign-in buttons. If Google blocks the sign-in for your account, add the account manually with an [app password](https://myaccount.google.com/apppasswords) instead (see [#86](https://github.com/QingJ01/Pebble/issues/86)).
- **Other providers:** type your address and Pebble fills in the server settings for common providers. Most Chinese providers (QQ, 163, 126, 139, Sina…) and iCloud need an authorization code or app password from the provider's web settings, not your sign-in password.

### Where your data lives

Pebble keeps its database, search index, attachments, logs and preferences in the system app-data folder. To keep them somewhere else, before starting Pebble:

- set `PEBBLE_PROFILE_DIR` to an absolute path, or
- put `pebble-profile.txt` next to the executable, with an absolute path or a path relative to the executable on its first line, or
- create a `pebble-profile` folder next to the executable to keep the data beside the app.

The new location is used from the next launch.

## AI and MCP

Every AI feature is off until you set up a model, and MCP stays off until you turn it on. Follow-ups, reminders, deadlines, the daily briefing and smart notifications work without either.

### Setting up a model

1. Open Settings → AI & Translation.
2. Under **Model connections**, choose **Add an API service** and enter an OpenAI-compatible endpoint, its API key and a name, or choose **Continue with ChatGPT** and sign in in your browser.
3. Use **Test** to check the connection, then pick the connection and model for the assistant and, if you like, for translation.

Local models in Ollama or LM Studio keep your mail on this computer. Endpoints on a private network (for example `http://192.168.1.10:3425`, `10.x`, `.local` names) may use plain HTTP and skip the global proxy; public addresses need HTTPS. Removing a connection names the features that use it; they stop rather than switch to another, possibly paid, service.

**ChatGPT plan.** Your plan is used only for what you ask: chat questions, **Ask Pebble about this** and clicking Translate. Notification help, summaries, the briefing and MCP never use it, and nothing falls back to a paid API; give the assistant an API connection for those. The sign-in is kept in Pebble's encrypted storage on this computer and never put in backups. Disconnecting signs out.

### What is sent, and when

| Feature | When | What goes to the model |
| --- | --- | --- |
| Chat, **Ask Pebble about this** | When you ask | Your question and the mail the assistant searches for or reads to answer it. |
| LLM translation | When you click Translate | The text to translate. |
| AI help with notifications | New mail in the accounts you turn on | Sender, subject and whether you're in To. The start of the text, with codes masked, only if you allow it. |
| AI summary of each mail | The first time a mail card shows in the assistant; on by default once a model is set up | Sender, subject and the start of the mail, with codes masked. |
| AI summary in the briefing | Once a day, off by default | The senders and subjects in the briefing, with codes masked. |

Settings → Notifications shows the endpoint each automatic feature sends to. The AI summaries can be turned off there.

For now, Gmail accounts are left out of chat, **Ask Pebble about this**, AI help with notifications, AI summaries and MCP. Follow-ups, reminders and the deadlines Pebble finds itself work for Gmail too.

### Connecting an MCP client

1. Start Pebble and turn on **Let MCP clients use Pebble** in Settings → Connections. Pebble has to be running for clients to reach it.
2. Copy the command shown there into your MCP client, or paste the **Claude Desktop configuration** into Claude Desktop's config file. It has this shape; the real path and endpoint differ per computer and profile, so copy them from Pebble:

   ```json
   {
     "mcpServers": {
       "pebble": {
         "command": "<path to Pebble>",
         "args": ["--mcp", "--endpoint", "<endpoint shown in Pebble>"]
       }
     }
   }
   ```

3. The first time the client connects, Pebble asks whether to allow it. Choose an access level for each account.

| Access level | Tools the client can use |
| --- | --- |
| Search (sender, subject, date) | `mail_list_accounts`, `mail_search`, `mail_list_recent`, `mail_list_open_items` |
| Search with snippets | The same, with snippets in the results |
| Full text | Also `mail_get_thread` and `mail_get_message` |
| Full text and draft proposals | Also `mail_propose_draft`, `mail_proposal_status` and `mail_follow_up` |

With full text, mail content goes to that app and its AI model, and Pebble can't control what happens to it there. Approve only an app you've just set up yourself: Pebble can't verify which program is asking, since the name is whatever the app says, and once approved any program running under your account could use the connection. Connected apps, their access and the audit log are in Settings → Connections, where you can change access or disconnect an app.

## Development

### Prerequisites

- Rust (stable)
- Node.js 22.18 or newer
- pnpm 9
- The [Tauri system dependencies](https://tauri.app/start/prerequisites/) for your platform

### Run from source

```bash
git clone https://github.com/QingJ01/Pebble.git
cd Pebble
pnpm install
cp .env.example .env   # optional: OAuth client IDs for Gmail / Outlook
pnpm dev
```

`pnpm dev` starts the Vite frontend and the Tauri app together.

### OAuth configuration

Gmail and Outlook sign-in need your own OAuth client IDs in `.env`. IMAP and POP3 accounts work without them.

| Variable | Description |
| --- | --- |
| `GOOGLE_CLIENT_ID` | Google OAuth client ID (a "Desktop app" client). |
| `GOOGLE_CLIENT_SECRET` | Optional. Set it if Google rejects the token exchange with `client_secret is missing`. |
| `MICROSOFT_CLIENT_ID` | Microsoft public/native client ID, redirect URI `http://localhost`. |
| `MICROSOFT_CLIENT_SECRET` | Optional; leave empty for public clients (PKCE). |

Builds embed the values at compile time, from the environment or else from `.env`; only debug builds also read them at runtime.

### Scripts

| Command | Purpose |
| --- | --- |
| `pnpm dev` | Run the desktop app in development mode. |
| `pnpm dev:frontend` | Run only the Vite frontend. |
| `pnpm verify` | Run the checks CI runs (Rust format, lints and tests; frontend tests and build). |
| `pnpm test` | Frontend tests (Vitest). |
| `pnpm check:i18n` | Check that English and Chinese strings match. |
| `pnpm build:frontend` | Type-check and build the frontend. |
| `pnpm build` | Build the desktop app for the current platform. |
| `pnpm build:windows` / `pnpm build:macos` / `pnpm build:linux` | Build installers for one platform (NSIS; `.app` + `.dmg`; AppImage, deb and rpm). |
| `cargo test --workspace` | Rust tests. |

Bundles are written to `target/release/bundle/`.

### Project structure

```text
Pebble/
|-- src/                    React frontend
|   |-- app/                App shell, title bar, startup hooks
|   |-- assets/             App icons
|   |-- components/         Shared UI (lists, reader, sidebar, dialogs)
|   |-- features/           Inbox, compose, search, Kanban, contacts,
|   |                       snoozed, starred, mail archive, assistant,
|   |                       AI, MCP connections, notifications, settings
|   |-- hooks/              React hooks, queries and mutations
|   |-- lib/                IPC API, i18n, helpers
|   |-- locales/            English and Chinese strings
|   |-- stores/             Zustand stores
|   `-- styles/             Global CSS and shared form styles
|-- src-tauri/              Tauri app, IPC commands, assistant and MCP server
|-- crates/
|   |-- pebble-core/        Shared types and errors
|   |-- pebble-store/       SQLite storage and migrations
|   |-- pebble-mail/        IMAP, SMTP, POP3, Gmail and Outlook sync
|   |-- pebble-search/      Tantivy search index
|   |-- pebble-privacy/     HTML sanitizing and tracker blocking
|   |-- pebble-crypto/      Credential encryption
|   |-- pebble-oauth/       OAuth 2.0 with PKCE
|   |-- pebble-rules/       Rules engine
|   |-- pebble-notify/      Smart notification triage and deadlines
|   |-- pebble-notify-eval/ Evaluation tool for smart notifications
|   |-- pebble-mcp/         Local MCP bridge (stdio) to the running app
|   |-- pebble-translate/   Translation providers
|   |-- pebble-webdav/      WebDAV backup
|   `-- pebble-bench/       Benchmark for lists, search and rendering
|-- tests/                  Frontend tests
`-- site/                   Project website and screenshots
```

### Tech stack

| Layer | Technology |
| --- | --- |
| Desktop shell | Tauri 2 |
| Backend | Rust |
| Frontend | React 19, TypeScript |
| State | Zustand, TanStack Query |
| Database | SQLite (rusqlite) |
| Search | Tantivy |
| Styling | Tailwind CSS 4 and app CSS |
| Localization | i18next |

## Keyboard shortcuts

| Shortcut | Action |
| --- | --- |
| `J` / `K` | Next / previous message |
| `Enter` | Open message |
| `E` | Archive |
| `S` | Star |
| `R` / `A` / `F` | Reply / Reply all / Forward |
| `C` | New message |
| `/` | Focus search |
| `Ctrl+K` | Command palette |
| `Ctrl+Shift+I` / `Ctrl+Shift+K` | Inbox / Kanban board |
| `Ctrl+Shift+F` | Search |
| `T` | Translate selected text |
| `Ctrl+Shift+T` | Bilingual view |
| `Esc` | Close or go back |

All shortcuts can be changed in Settings → Shortcuts.

## Pebble Web

Prefer the browser? **[Pebble Web](https://github.com/QingJ01/Pebble-Web)** is a self-hosted version that runs in Docker and shares Pebble's Rust core and React frontend.

```bash
curl -fsSL https://raw.githubusercontent.com/QingJ01/Pebble-Web/main/docker-compose.yml -o docker-compose.yml && docker compose up -d
```

## Status

Pebble is under active development and fine for daily use, but mail clients handle sensitive data and providers behave differently. Keep backups of important mail, and check the [changelog](CHANGELOG.md) before upgrading: some releases migrate the database on first launch (Pebble backs it up first).

## Contributing

Issues and pull requests are welcome. Keep patches focused and add tests for behaviour changes where practical. Before opening a pull request, run `pnpm verify`: it runs the same checks as CI.

## License

Pebble is licensed under the [GNU Affero General Public License v3.0](LICENSE).

---

<p align="center">
  Built by <a href="https://github.com/QingJ01">QingJ</a>.
</p>
