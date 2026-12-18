# Changelog

All notable changes to Pebble will be documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project uses semantic version tags.

## [Unreleased]

## [0.3.1] - 2026-12-17

### Added

- Settings has one AI & Translation tab. Each AI service is set up once as a model connection, and the assistant and LLM translation each pick a connection and a model. Your current assistant and translation settings become connections on first start, without entering keys again. Removing a connection names the features that use it; they stop rather than switch to another, possibly paid, service. DeepL, DeepLX and generic API translation are unchanged (#156, #157).
- Continue with ChatGPT: sign in with your ChatGPT Plus or Pro account in the browser, and the assistant's chat and translation can run on your plan. The plan is used only for what you ask, such as a chat question or clicking Translate. Notification help, the daily briefing, mail summaries and MCP never use it, and nothing falls back to a paid API. The sign-in stays in Pebble's encrypted storage on this computer and is never put in backups. Disconnecting signs out (#155, #157).
- Pebble checks GitHub for a new release once a day, the first time a minute after start-up, and shows a notice with a Download button once for each new version. If Pebble is in the tray, the notice waits until you open the window. Nothing is downloaded or installed by itself. It's on by default; turn off Check for updates automatically under Settings → About.

### Changed

- Sync now runs a full sync of every folder: new mail, read state, stars and deletions (#120).
- Notices (toasts) share one quieter card style. The update notice shows the new version and the one you're on.

### Fixed

- Mail read or starred in another client, such as webmail, shows that way in Pebble within a minute on servers that support CONDSTORE, and right away when you switch to Pebble's window or press Sync now. Before, it could take 15 minutes (#120).
- Emptying Trash and deleting or moving many messages at once no longer fail on Windows with "Access is denied (os error 5)" when another program, such as antivirus, Windows Search or a sync tool, has Pebble's search index open (#154).
- When an account's saved password can't be decrypted on this device (after moving to another computer or Windows user, or reinstalling the system), Pebble says so instead of "Decryption failed: aead::Error". Edit account can now fix it: enter the password and both servers with their ports. Before, the only way out was deleting the account and its local mail. Security follows the usual one for the port (SSL/TLS on 993 and 465, STARTTLS on 143 and 587) unless you choose another (#137).
- The Test Connection result shows under the account it was run for, not under the last account (#137).
- Check for updates in About uses the global proxy, gives up after 15 seconds, and no longer reports the installed version as new.
- LLM translation endpoints that end in `/v1` no longer get `/v1/v1` (#157).
- Search results fill the width when no message is open.

### Upgrade notes

- No database migration. On first start, the assistant's and translation's model settings become model connections. If you go back to 0.3.0, set up the assistant's model and LLM translation again there, and note that 0.3.0 can't restore a backup made with 0.3.1 that includes LLM translation.

## [0.3.0] - 2026-12-15

### Added

- Added the Pebble assistant: a new Assistant view in the sidebar where Pebble posts on its own about mail waiting for your reply, follow-ups that are overdue, deadlines found in mail and a daily briefing. Answer with quick replies such as Reply, Remind me tomorrow or Stop following (#107, #122, #125).
- Follow a thread with the bell in the reader, or turn on "remind me if there's no reply in N days" in compose: Pebble tells you when they reply, or reminds you when they don't (#122).
- Deadlines in Chinese and English mail are noted in the assistant when the mail arrives, with one reminder before they're due unless you've already replied. Upcoming deadlines show in the side column and the daily briefing (#125).
- Chat with the assistant about your mail once a model is set up in Settings → AI assistant. Any OpenAI-compatible endpoint works, including Ollama and LM Studio. It can search mail, read threads and propose drafts that you review in the composer, but it can't send, delete, move or forward mail. "Ask Pebble about this" in the reader toolbar asks about the open message. The conversation is stored encrypted (#124, #128).
- Added smart notifications under Settings → Notifications, a new tab that now also holds the desktop-notification switch. Choose All new mail, Smart (people you write to, replies to your mail, followed threads and VIPs notify; newsletters and unknown senders go to the digest) or Important only, for all accounts or per account. Quiet hours, VIPs and muted senders (also set from the bell next to the sender in the reader) are there too, with a log that says why each message did or didn't notify. If you already have accounts, Pebble stays on All new mail; a fresh install starts on Smart (#121).
- Optional AI help with notifications, turned on per account: for mail the rules leave to your notification mode, the model decides whether it interrupts you or waits for the digest, and it can never silence mail. The settings show exactly what is sent and to which endpoint, and corrections you make in the digest or the log are used as examples. Once a model is set up, the assistant's mail cards show a one-line AI summary in the app's language (on by default; turn off AI summary of each mail in Settings → Notifications), and the daily briefing can start with a short AI summary (off by default) (#125, #128, #145).
- Added a local MCP server. With Settings → Connections → "Let MCP clients use Pebble" turned on (it's off by default), AI apps on this computer such as Claude Desktop and Cursor can search and read your mail through Pebble. Each app has to be approved in Pebble and gets only the accounts and the level you choose: search, snippets, full text, or full text with draft proposals and follow-ups. Access can be revoked at any time and requests are kept in an audit log. MCP clients can't send, forward, move or delete mail, or open attachments (#127, #128).
- For now, Gmail accounts are left out of chat, "Ask Pebble about this", AI help with notifications, AI summaries and MCP. Follow-ups, reminders and the deadlines Pebble finds itself work for Gmail too (#107).
- Nested folders show as a collapsible tree in the expanded grouped sidebar. Each shows its own name, with the full path as its tooltip. Sub-folders start expanded, Pebble remembers the ones you collapse, and a collapsed parent shows the unread total of its sub-folders. Gmail's All Mail, Important and Starred are grouped under Gmail (#119).
- The Delete key moves the selected message to Trash, with Undo, and can be rebound like other shortcuts. Optional Vim keys, off by default under Settings → Shortcuts: dd, gg / G, Ctrl+D / Ctrl+U, h / l, x to pick the row the keyboard cursor is on, u to undo, ? for shortcuts, and gi / gs / gd / ga / gt for Inbox, Sent, Drafts, Archive and Trash (#118, #147).
- Added a portable Windows build, `Pebble_<version>_x64-portable.zip`: unzip and run `Pebble.exe`, no installer needed. Mail and settings stay in the same folder the installed version uses, unless you create a `pebble-profile` folder next to `Pebble.exe` (#146).
- The reading pane toolbar can be customized: right-click it, use Customize toolbar… in its More menu, or go to Settings → Appearance to hide Reply all, Forward, Star, Archive, Move or Add to kanban. Hidden buttons stay in the More menu (#144).
- Ctrl+A (⌘A on macOS) in the mail list selects every loaded message (#143).
- Move to folder has a search box instead of a drop-down: type any part of a folder's path or of the name the sidebar shows (such as Spam), pick with ↑/↓ and press Enter to move. Accents are ignored (#135).

### Changed

- "Trust sender" now also lets that sender's tracking pixels and tracker-domain images load, so it differs from "Trust images", which still only loads images. Trackers in CSS and external stylesheets stay blocked for both. Mail without a sender address can't be trusted (#131, #132).
- Mail rules now run before Pebble decides whether to notify, so mail that a rule marks read or moves away no longer notifies (#121).
- Linux packages are now named `pebble-mail`, because Fedora's Let's Encrypt ACME test server is also called `pebble` and `dnf upgrade` could replace Pebble with it. The command is now `pebble-mail`, and the downloads are `pebble-mail_<version>_amd64.AppImage`, `pebble-mail_<version>_amd64.deb` and `pebble-mail-<version>-1.x86_64.rpm`. The deb replaces the old `pebble` package by itself. On Fedora, install the new rpm, then remove `pebble` only if `rpm -qi pebble` shows the old Pebble mail client (version 0.x); see the README. Mail, settings and launch at login carry over, and so does Pebble as the default mail app once the old package is gone. If Pebble was pinned to your dock or taskbar, pin it again (#116).

### Fixed

- A dropped IMAP connection could make Pebble treat a folder as empty on the server and remove all of its messages. That no longer happens, and mail lost this way in the last 30 days comes back: after upgrading, each folder is checked once against the server and the messages it still has are restored (#134, #136).
- New IMAP accounts sync Sent, Drafts, Archive and Trash from the start instead of only Inbox. Spam and other folders stay opt-in, and existing accounts are unchanged (#117).
- The Linux AppImage starts again on systems with glibc older than 2.43. Linux packages are now built on Ubuntu 24.04 and need glibc 2.39 or newer (#149, #150).
- On Linux, Latin text and curly quotes are no longer drawn by a CJK font with full-width quotes (#139).
- On macOS, the Dock icon is the same size as other apps' instead of about a quarter larger (#145).
- On macOS, the From field in compose matches the other rows instead of drawing as a raised pop-up button (#145).
- Translation and Assistant model endpoints on a private network (for example `http://192.168.1.10:3425`, `10.x`, `172.16–31.x`, `.local` names) can use plain HTTP, and requests to them skip the global proxy, which can't reach a local server. HTTPS is still required for public addresses (#141).
- With several messages selected, the "N selected" label no longer runs under the action icons in a narrow mail list (#142).
- IMAP accounts keep retrying when the first connection fails, for example when Pebble starts with Windows before the network or a proxy is ready. Before, such an account only synced once the window was opened, so mail that arrived meanwhile showed up without a notification (#152).
- On IMAP servers that accept IDLE but don't report new mail over it, new mail is found within about two minutes and notified, instead of waiting for the 15-minute full sync or for the window to be opened (#152).
- HTML mail renders closer to how a browser shows it: the mail's own `body` styles, right-to-left text and language apply, styles meant only for Outlook desktop are ignored, and tables keep the cell spacing the sender set (#140).

### Security

- Updated the SMTP library lettre to 0.11.26, which fixes injecting SMTP commands or mail headers through line breaks, and slow handling of very long line endings (RUSTSEC-2026-0666, -0668, -0669).

### Upgrade notes

- Upgrading from 0.2.1 applies five database migrations (v24 to v28) for notifications, the assistant and MCP. Before migrating, Pebble saves a backup next to the database, `pebble.db.v23-<timestamp>.bak` (`.v22-` when upgrading from 0.2.0). Pebble 0.2.1 can't open the upgraded database. To go back to it, quit Pebble, delete `pebble.db-wal` and `pebble.db-shm` if they exist, and rename the backup to `pebble.db`; anything changed since the upgrade is lost.
- If you already have accounts, Pebble keeps notifying for all new mail. The daily briefing and reminders about mail waiting for your reply are on by default; turn them off under Settings → Notifications → Pebble keeps an eye out. The AI features need a model to be set up first, and MCP stays off until you turn it on.

## [0.2.1] - 2026-11-27

### Added

- Added an unread-only filter for message and thread lists. A message you open stays listed until you change the filter, folder or view (#75, #112).
- Added automatic IMAP/SMTP settings from the email domain for common providers, with hints when an app password or OAuth sign-in is needed (#36, #112).
- Added an Appearance setting for HTML mail in the dark theme: keep a light card, darken simple mail, or always dark (#103, #112).
- Added drag and drop of messages onto sidebar folders, with the same rules, Undo and partial-failure reporting as Move To (#80, #112).
- Added a launch splash with the Pebble logo and a loading line. When a database upgrade is needed after an update, it runs in the background and the splash shows its progress instead of the app appearing frozen (#113).

### Changed

- Restored the amber accent colour, and refreshed secondary buttons, option cards and the Settings navigation (#113).
- Redesigned the Kanban board: a header with open and done counts, clearer columns with empty-state drop zones, richer cards, and quick actions to mark a card done, reopen it or remove it (#113).
- Unread list pages use a dedicated index, so they stay fast in large folders (#112).
- Refreshed the README and website with current features and screenshots (#113).

### Fixed

- Quitting (including macOS Cmd-Q) is held while a database upgrade is running, and still works if startup fails (#113).
- mailto: links opened while Pebble is starting or upgrading are no longer lost (#113).

### Upgrade notes

- The first launch applies a small database migration (an index for unread lists). Automated tests and package builds cover this release; the background upgrade path has not yet been exercised in a packaged build.

## [0.2.0] - 2026-11-26

### Added

- Added Undo Send and local scheduled sending: queued messages are encrypted on disk, use UTC deadlines, can be edited or cancelled, and survive restarts. A send whose outcome is uncertain is held for review instead of being retried automatically, and quitting (macOS Cmd-Q, tray Quit or closing the window) asks for confirmation while sends are pending (#105).
- Added folder management: create and rename folders, and Move To for one or many messages, with correct IMAP namespace handling and Gmail labels preserved. Moves are queued durably and can be undone from the toast (#105).
- Added image and PDF attachment preview and Save All, which never overwrites existing files (#105).
- Added a local mail archive (Settings → Local mail archive) with EML and mboxrd import and export. Imported mail stays on this device and is never uploaded (#105).
- Added a right-click menu on message rows with mark as read/unread (#108, #109).
- Added account badges: in lists that mix accounts (the unified inbox, search results), each row shows a small monogram in the account's colour.
- Added account filter chips to the unified folders ("All" plus one chip per account, with unread counts).
- Added a compact sidebar rail for narrow windows: one badge per account opens that account's folders. "Toggle sidebar" opens the full sidebar as a drawer over the content.
- Added explicit retry for failed Outbox sends, with a warning to check Sent first to avoid duplicates (#104).

### Changed

- Redesigned the interface on a shared design system: consistent spacing, colours, borders, buttons, inputs, dialogs, menus and focus states in light and dark themes, one content edge in the reader, and calmer use of the accent colour.
- Archive, delete and mark-as-spam now share one action flow with Undo, partial-failure reporting (failed messages stay selected) and rollback that only touches the affected messages.
- Thread rows and search results show sender names instead of bare addresses.
- Reply quotes now appear inside the editor and are expanded by default; quoted remote resources are removed (#109).
- The account colour palette no longer includes orange, amber or red, which read as brand, star and danger colours. Saved colours are kept.
- Notification and tray text follows the app language, and new-mail notifications are skipped while Pebble is focused.
- Faster large mailboxes: message bodies are stored separately and paged with cursors, first syncs for Gmail, Outlook and IMAP stream and resume, IMAP uses `CHANGEDSINCE`, and search indexing is batched (#110).
- Offline actions are replayed in order per message; repeated or cancelling actions are merged, and sync no longer overwrites changes that are still queued (#110).

### Fixed

- Fixed signature images and other inline images not showing when the sender used a non-standard image type (such as `image/jpg` or `application/octet-stream`) or a differently cased or URL-encoded `cid:` reference (#102).
- Fixed several sanitizer and privacy bypasses: `<svg><style>` content, relative and protocol-relative links navigating the main window, and remote resources in embedded CSS. Email CSS is now confined to the message area (#110).
- Fixed batch operations failing on very large selections by chunking database queries; multi-chunk deletes are atomic (#108, #109).
- Fixed saved drafts losing recipients, Bcc, editor mode or attachments when resumed, and local-only drafts being sent through remote delete operations (#104).
- Fixed threading for Gmail (`threadId`), Outlook (`conversationId`) and out-of-order IMAP mail, and kept thread and selection state per account (#110).
- Fixed Gmail and Outlook re-running rules when an existing message was updated, and IMAP first syncs missing read and starred state (#110).
- Fixed batch delete from Gmail system folders such as Sent, and reported batch deletes where nothing was deleted as failures.
- Fixed the reader staying on a message that was deleted elsewhere; it now shows "Message not found" with a Back button.
- Fixed the macOS title bar showing the native window title over the app's own title, and aligned the traffic lights with it.

### Security

- Passwords, tokens and API keys are no longer sent to the frontend; translation endpoints are validated, release builds ignore `.env`, and attachment save paths are restricted (#110).
- Backups now use Argon2id with a minimum 12-character password for new backups, and a tampered backup can no longer change translation settings. Existing shorter passwords still restore (#110).
- Data encrypted in the legacy format is re-encrypted at startup; the old format is then refused (#110).
- Logs rotate daily, and exported logs mask email addresses and home directories (#110).

### Upgrade notes

- The first launch runs a database migration that rewrites the message table. It can take a while on large mailboxes, and disk use roughly doubles until the automatic pre-migration backup is cleaned up. Pebble refuses to open a database created by a newer version.
- Emptying Trash for several accounts while offline now waits until you are back online, like single deletes.
- Accounts without a saved colour may get a different colour from the new palette.
- Automated tests and package builds cover this release, plus native macOS checks against local IMAP and SMTP test servers. Live Gmail and Outlook accounts, POP3 and the native Windows and Linux UI have not been exercised.

## [0.1.6] - 2026-11-05

### Added

- Added per-account sync ranges (all mail, 30/90/365 days, or a custom number of days) for IMAP, Gmail and Outlook, selectable before the first sync and editable later. Widening the range backfills earlier mail; narrowing it keeps existing local mail (#99, #100).
- Added a grouped sidebar style with a switch back to the classic layout in Appearance settings; the grouped layout keeps every folder reachable (#97).
- Added collapsible recipient chips for messages with many participants, plus file-type icons and card styling for attachments (#97).

### Changed

- Strengthened typography in the message list and message detail, and restyled the thread sender card (#97).

### Fixed

- Fixed unreadable default links in dark-mode email bodies on macOS WebKit and other webviews (#76, #98).
- Fixed email body styles (including the dark-mode light canvas and authored inline styles) being blocked in packaged builds, where Tauri's injected `style-src` nonce disabled `'unsafe-inline'`.
- Fixed archiving with IMAP when the server Archive folder was selected after the local fallback Archive had been created: archive now targets the server folder, the empty fallback is removed, and the destination UID is recorded so later flag changes target the moved message.
- Fixed replies not joining their original conversation because parsed `In-Reply-To`/`References` IDs lacked the angle brackets used by stored Message-IDs. Previously mis-threaded messages are not regrouped.
- Restored attachment cards and downloads inside expanded conversation messages.
- Fixed closing the window during startup quitting the app instead of hiding to the tray; an explicit "quit on close" preference is still respected (#97).
- Pinned the macOS traffic-light buttons to the top-left titlebar corner (#97).
- Hardened sync recovery for range changes: IMAP UIDVALIDITY resets rebuild the mailbox without discarding cached mail outside the range, Gmail replays pending history before switching ranges, and Outlook avoids redundant per-page cache copies (#100).

### Upgrade notes

- POP3 cannot filter by date and always syncs all mail. Sync range cutoffs start at midnight UTC.
- Automated tests, package builds and native macOS checks against a local IMAP server cover this release. Live Gmail/Outlook range syncing, POP3 downloads and native Windows/Linux UI have not been exercised.

## [0.1.5] - 2026-09-09

### Added

- Added independent local account labels, visible alongside mailbox addresses, with v3 backup support and imports from v1/v2 backups (#79).
- Added OAuth mailbox verification and an in-place repair preview that preserves existing messages, user names, labels and account IDs (#78, #79).
- Added a one-time sender-name notice with a preview and a shortcut to account settings (#77).
- Added a local address book with searchable contacts, multiple labeled email addresses, favorites, notes, and quick create/edit actions from message participants (#81).
- Added recipient suggestions that prioritize saved contacts while retaining recent correspondents, with controls to suppress unwanted recent addresses (#81).
- Added standards-compatible vCard import and export with duplicate merging, partial-error reporting, UTF-8/folded-line support, and safe file/card limits (#81).
- Added contacts to local file and WebDAV settings backups, with backward-compatible imports (#81).

### Fixed

- Fixed partial Outlook sync updates clearing message subjects, bodies, metadata, and attachments after read or flag changes (#90).
- Fixed SMTP and Gmail dropping configured sender names. Structured From headers now support Unicode and punctuation, and outgoing retries preserve the stored sender identity (#77).
- Outlook now clearly shows its provider-managed sender name; changing a local label does not change the external identity. New OAuth accounts bind to a verified provider identity, and OAuth addresses cannot be changed through ordinary account editing (#77, #79).
- Settings restore preserves existing OAuth mailbox addresses and connected credentials instead of silently replacing them with another mailbox from a backup.
- Fixed copied-text feedback leaving a timer running after its popover was closed.
- Fixed vCard export/import losing whitespace at folded boundaries and treating carriage returns inside notes as new contact properties.
- Fixed participant actions associating a newly saved contact with an email address removed in the editor; recent-suggestion removal is now reachable by keyboard.
- Blocked queued SMTP sends after the account mailbox address changes, while retaining frozen names when only a name changes.
- OAuth remote drafts now use the same verified identity and connection as sending. Failed identity checks preserve encrypted local drafts without uploading them.
- Corrected backup restore feedback to explain that existing OAuth connections and mailboxes with local data are preserved.

### Upgrade notes

- Review existing sender names before sending: the old “Display name” setting is now included in SMTP/Gmail outgoing mail. Use the separate “Account label” for internal descriptions. Previously delivered messages are unchanged.
- Queued messages retain their original identity. Messages with missing or incompatible identities stop automatic retries and remain visible for review; unknown send outcomes are never automatically resent.
- Outlook sender names remain controlled by the mailbox service. This change does not enable aliases or delegated sending, and recipient address books may affect how names appear.
- New backups use schema v3. Upgrade other clients before importing them. Existing OAuth connections are preserved during restore; a new account can still restore its saved credentials. Settings backups do not include message bodies or attachments.
- Automated tests and package builds cover client behavior. Live SMTP/Gmail/Outlook recipient-side delivery has not been exercised for this release; provider rewriting and recipient address-book display remain outside the client guarantees. Verify your sender name with a test message before formal use.

## [0.1.4] - 2026-08-08

### Added

- Added custom and portable profile directories, including environment-variable, pointer-file, and executable-adjacent portable modes with profile-scoped frontend storage.
- Added CC recipient display and selectable IMAP sync folders; re-enabling a folder now backfills its complete message history (#74, #82).
- Added automatic compose subjects derived from the first attachment when the subject is otherwise empty.

### Changed

- Updated the desktop release metadata to version 0.1.4.
- Stored data-encryption keys in a keychain-safe hexadecimal format, with automatic migration and zeroization for legacy binary secrets (#22).
- Improved Linux AppImage startup by preferring Wayland when available while retaining X11 fallback, respecting explicit user configuration, and disabling binary stripping for release bundles.

### Fixed

- Fixed Outlook account setup so mailbox identity is resolved from Microsoft Graph without trusting incomplete local profile data.
- Hardened Gmail, Outlook, IMAP, and POP3 synchronization against UIDVALIDITY changes, stale cursors, pagination loops, attachment failures, duplicate provider IDs, and interrupted indexing or database commits.
- Made outgoing mail crash-safe by persisting the message, attachments, and send state before dispatch; uncertain outcomes are never retried automatically, API-provider placeholders are removed after confirmation, and SMTP copies move atomically to Sent.
- Made attachment downloads, draft replacement, trash deletion, and pending remote operations transactional and idempotent, including recovery after restarts and already-absent remote messages.
- Bound encrypted records to their storage identity with authenticated encryption, migrated legacy ciphertext safely, and prevented proxy, tracker, signature, template, and cloud-setting state from leaking across records or racing with user updates.
- Fixed compose attachment staging, autosave retries, Strict Mode lifecycle handling, rapid realtime preference changes, and several confirmation, selection, accessibility, and starred-message UI races.
- Hardened tagged release automation against unsafe tag interpolation, incomplete artifact sets, concurrent publication, and accidental overwrites of existing GitHub Releases.

## [0.1.3] - 2026-07-01

### Added

- Added an option to launch Pebble automatically when you sign in to your computer, under General settings → Startup Behavior (#64).
- Added a per-account option to allow unencrypted (plaintext) IMAP/SMTP connections for legacy servers that only support plaintext, shown as an explicit opt-in with a security warning when a connection's security is set to "None" (#70).

### Changed

- Updated the desktop release metadata to version 0.1.3.

### Fixed

- Fixed some email links being shown with a literal `&amp;` (for example in password-reset URLs) by no longer double-escaping ampersands when auto-linking plain-text URLs (#68).
- Fixed the account connection test reporting a false "passed" for accounts with a blank username: it now performs a real authenticated login, so authentication failures surface during testing instead of only after the account is added (#60).
- Fixed the startup window background color and title-bar theme so the window matches the active theme immediately on launch.

## [0.1.2] - 2026-06-15

### Changed

- Updated the desktop release metadata to version 0.1.2.

### Fixed

- Fixed DeepL and DeepLX translation always failing with a `400 "source_lang not supported"` error by omitting the source language field when auto-detection is requested (#65).
- Fixed adding Outlook/Hotmail accounts: the username field is no longer required, and a blank username now defaults to the account email so app-password logins connect (#60).
- Prevented duplicate messages from appearing in the destination mailbox when a move operation is retried after a partial COPY/EXPUNGE failure.
- Prevented duplicate message rows from accumulating after a soft-delete followed by a re-sync, via a unique index on live `(account_id, remote_id)` rows.
- Prevented newly-arrived messages from being permanently missing from search results due to a race between the startup background reindex and concurrent sync.
- Preserved attachment filenames that were being altered on download and forwarding.
- Registered Pebble as the Windows mail client in the registry before opening the default-apps settings so "set as default" works reliably.
- Improved POP3 connectivity for legacy servers with a rustls→native-tls TLS backend fallback and optional TLS 1.0.
- Synced the native window background color with the active theme on macOS.

## [0.1.1] - 2026-06-03

### Added

- Added a tray preference to start Pebble hidden in the system tray at launch.
- Added native macOS traffic-light window controls in the title bar for a platform-idiomatic close/minimize/maximize experience.
- Added translation keyboard shortcuts, automatic settings backup, a default mail client preference, and a lightweight mode for the tray.
- Added local settings backup file export/import for cross-platform migration without WebDAV.
- Added optional encrypted WebDAV backup and restore for account passwords, OAuth tokens, and translation API keys.

### Changed

- Updated the desktop release metadata to version 0.1.1.

### Fixed

- Honored IMAP special-use folder attributes so the Trash, Sent, Drafts, Junk, and Archive flags reported by servers map to the expected local folders.
- Preserved email HTML container styles (such as `html`, `body`, and wrapper element rules) so sanitized messages keep their original layout.
- Stripped HTML and CSS from email preview snippets so list rows show clean plain-text previews instead of markup.
- Stopped retrying permanent authentication errors for pending mail operations, surfaced clearer status, and allowed dismissing failed operations from settings.
- Added missing English and Chinese translations for the new automatic backup, default mail client, and pending operations controls.
- Surfaced translation keyboard shortcuts in the settings page and fixed the wallpaper mode settings background rendering.

## [0.1.0] - 2026-05-28

### Added

- Added POP3 account support, including account setup, sync, provider dispatch, folder/message operations, and backup/restore metadata handling.
- Added an account-level option to allow invalid TLS certificates for IMAP and SMTP connections, including connection testing and settings UI support.

### Changed

- Updated the desktop release metadata to version 0.1.0.

### Fixed

- Recovered from invalid stored data-encryption keys by replacing malformed keyring entries instead of failing startup.
- Avoided repeated IMAP incremental fetches by checking UIDNEXT and searching for UIDs newer than the local cursor before fetching message bodies.
- Fixed TLS certificate policy localization in English and Chinese.
- Disabled WebKitGTK accelerated compositing for Linux AppImage launches when the user has not set `WEBKIT_DISABLE_COMPOSITING_MODE`, working around Wayland/Hyprland repaint stalls where the UI only updates after resizing.

## [0.0.9] - 2026-05-23

### Added

- Added Pebble Web self-hosted edition information to the public site and README documentation.
- Added Arch Linux AUR installation instructions.

### Changed

- Expanded release automation to build and upload Windows, macOS, and Linux packages from tagged releases.
- Improved Linux package build handling and form focus-visible styling.

### Fixed

- Added `native-tls` fallback for IMAP TLS and STARTTLS connections when servers only offer DHE cipher suites unsupported by `rustls`, including `imap.sina.cn`.
- Improved email CSS rendering by preserving embedded styles in relaxed mode and allowing remote stylesheets in unrestricted or trusted-sender modes.
- Removed an overly strict home-directory check that could block attachment downloads.
- Hid the compose floating action button while reading message details.
- Fixed sidebar view switching so repeated navigation cannot get stuck on stale UI state.

## [0.0.8] - 2026-05-16

### Added

- Added configurable custom background images with fit, contain, tile, and opacity controls.

### Fixed

- Displayed recipients in sent-mail message lists instead of showing the sender as the current account.
- Fixed Gmail history sync handling and modal backdrop behavior.
- Routed translation requests through the configured global proxy.

## [0.0.7] - 2026-05-09

### Added

- Added image paste support in the compose editor so clipboard images can be staged and sent as attachments.

### Fixed

- Updated Outlook local remote IDs after Graph API folder moves, including batch archive and delete paths, so follow-up actions no longer use stale message IDs.
- Enabled TLS 1.2 support for IMAP and SMTP connections to improve compatibility with older mail servers.
- Treated rustls unexpected EOF and missing TLS `close_notify` disconnects during IMAP polling as retryable connection interruptions.
- Improved IMAP compatibility for Tencent enterprise mail and other Coremail-based providers that require IMAP ID before login.
- Displayed the actual translate settings save and test error instead of a generic object string.
- Prevented modal dialogs from closing when text selection drags finish outside the window.

## [0.0.6] - 2026-05-05

### Added

- Added the receiving account to the message detail header so all-account views show which mailbox received the selected email.

### Changed

- Polished the compose leave confirmation flow.
- Simplified unread row indicators while keeping unread messages visually distinct.

### Fixed

- Fixed notification clicks so they route directly to the target message.
- Improved mail sync reliability, including IMAP realtime polling fallback handling for empty Inbox baselines, UIDVALIDITY resets, same-count mailbox changes, sync failures, and local UID baselines.
- Refreshed folder unread counts immediately after read-state changes, message moves, batch actions, secondary message actions, command read changes, and sync completion events.
- Made unread message and thread rows more visible in dark mode.
- Preserved sanitized HTML email layouts and stabilized Shadow DOM rendering so full-height wrappers, gray canvases, and delayed layout jumps do not obscure message content.
- Preserved hidden email preheader clipping styles so preview text remains hidden instead of rendering as one character per line.
- Honored fully trusted senders in privacy rendering so trusted senders can load images and tracker resources according to the selected trust level.
- Stabilized the sidebar bottom navigation so Snoozed, Kanban, and Settings remain clickable when wide message content is visible.

## [0.0.5] - 2026-05-04

### Added

- Added `mailto:` deep-link support so email links can open Pebble compose with parsed recipients, subject, and body.
- Linkified plain-text URLs and email addresses in rendered message bodies.
- Added Linux AppImage packaging, Ubuntu CI package builds, tagged-release AppImage uploads, and Linux native credential storage support.

### Changed

- Improved desktop notification setup and status reporting, including Windows toast environment handling and development loading behavior.
- Refined the sidebar account selector width, alignment, and spacing.

### Fixed

- Fixed sending compose messages while contact recipient selection is still pending.
- Fixed opening links from rendered email bodies, including browser links and email-address links.
- Kept the new-notification red dot on the tray icon only.
- Clarified invalid WebDAV backup errors when a server returns an empty or HTML response instead of a Pebble backup file.
- Fixed CI issues that blocked Linux AppImage artifact generation.

## [0.0.4] - 2026-05-01

### Added

- Added global mail proxy settings for account connectivity.
- Added OAuth account proxy controls so Google and Microsoft account flows can use account-specific proxy settings.
- Added account color presets and automatic default colors for newly added accounts.
- Added account color markers in the all-accounts message list when multiple accounts are visible.
- Added first-launch language detection: Chinese system locales start in Chinese, and other locales start in English.

### Changed

- Reorganized proxy settings into clearer global and per-account sections.
- Refined the compose editor layout with a single compact toolbar, a full-height editor surface, and consistent rich text, Markdown, and HTML mode controls.
- Replies now open with a clean editable reply area while the original message is shown as a collapsed read-only quote; the quote is still appended when the reply is sent.
- Unified sidebar system folder ordering across all-accounts and single-account views so folders no longer jump when switching accounts.

### Fixed

- Persisted automatically assigned default account colors.
- Preserved existing account colors when restoring older WebDAV backups that do not contain color metadata.
- Fixed OAuth account editing so disabled/custom proxy mode is preserved correctly.
- Prevented account proxy settings from temporarily losing account metadata while settings are loading.
- Hid account color markers when a single account is selected or only one account exists.

### Documentation

- Documented the macOS quarantine workaround command `sudo xattr -cr` for users who need to run unsigned builds.

## [0.0.3] - 2026-04-30

### Added

- Added unsigned macOS app and DMG build scripts, current-platform desktop build routing, macOS CI packaging, and tagged release DMG artifact uploads.
- Added the macOS `.icns` bundle icon required by Tauri's macOS application bundle.

### Changed

- WebDAV restore now replaces local rules and Kanban cards/notes while merging account metadata from the backup, and restore previews disclose Kanban note counts.

### Fixed

- Enabled the native macOS Keychain backend for local credential encryption.
- Made search over subject, sender, and recipient short fields case-insensitive for Latin text, and trigger a search index rebuild for older case-sensitive indexes.
- Indexed locally saved sent and queued outgoing messages so they appear in search results.
- Moved compose drafts, templates, and signatures out of frontend `localStorage` and into encrypted backend secure storage.
- Protected in-progress compose content from being overwritten when account, signature, or language-dependent defaults change.
- Added retry scheduling, exponential backoff, and a maximum attempt limit for pending mail operations.
- Aligned offline batch mail operations with single-message optimistic local commit behavior.
- Staged compose attachments through the backend so valid selected files no longer depend on fragile frontend path handling.
- Moved Kanban context notes out of frontend `localStorage` and into encrypted backend secure storage, with one-time legacy note migration.
- Hardened HTML email CSS sanitization against escaped `url()` tokens that could trigger remote loads in strict privacy mode.
- Prevented duplicate same-account sync workers by keeping the startup placeholder lock alive until the real worker replaces it.
- Report realtime restart failures back to the UI instead of silently accepting preference changes after all or part of sync restart failed.

## [0.0.2] - 2026-04-29

### Added

- Added tray and background-running controls so Pebble can close to the system tray, restore from the tray menu, and keep the close-to-background preference in app state.
- Added localized tray menu labels and status bar copy for background sync behavior.
- Added public privacy policy and terms of service pages for Google OAuth app verification.
- Added English and Chinese language switching for the privacy policy and terms pages.
- Added Cloudflare Workers site deployment configuration for the public site.
- Added the LINUX DO friend link to the English and Chinese README files.

### Changed

- Themed native form controls and focus-visible styling so inputs, selects, textareas, and buttons fit the dark UI.

### Fixed

- Improved attachment download reliability by saving duplicate target filenames with a unique suffix instead of failing.
- Staged local draft, outbox, and sent-message attachments into Pebble's app data directory so downloads no longer depend on the original selected file path.
- Persisted IMAP attachments before notifying the frontend about newly synced messages.
- Refined Gmail attachment parsing so large body parts are not shown as attachments and inline content-ID images stay out of the download list.
- Added clearer attachment download failure messages and backend download logging.
- Fixed the Cloudflare Worker site target and migrated the site config to the JSONC Workers format.

## [0.0.1] - 2026-04-27

### Initial Release

Pebble 0.0.1 is the first public test release.

This release includes:

- Gmail, IMAP, and experimental Outlook account support.
- Aggregated mailbox views across connected accounts.
- Local mail storage, search indexing, attachments, rules, trusted senders, and application settings.
- Message reading, compose, drafts, sent mail persistence, local outbox fallback, and pending remote write retries.
- Realtime and near-realtime sync infrastructure for Gmail, IMAP, and Outlook.
- Inbox, search, starred, snoozed, kanban, settings, diagnostics, and pending remote writes views.
- Privacy controls for remote images, trusted senders, tracker blocking, sanitized HTML rendering, and safer attachment filenames.
- Desktop notifications with click navigation.
- Custom title bar with consistent app logo rendering on Windows.
- OAuth client secrets are included in release builds when configured.
- English and Chinese README documentation.
- GitHub Actions CI and tag-driven Windows NSIS installer packaging with SHA256 checksum files.

### Notes

- Windows installers are not code-signed yet, so Windows SmartScreen may show a warning.
- Outlook support is still experimental and depends on Microsoft Graph permissions configured by the user.

[Unreleased]: https://github.com/QingJ01/Pebble/compare/v0.3.1...HEAD
[0.3.1]: https://github.com/QingJ01/Pebble/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/QingJ01/Pebble/compare/v0.2.1...v0.3.0
[0.2.1]: https://github.com/QingJ01/Pebble/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/QingJ01/Pebble/compare/v0.1.6...v0.2.0
[0.1.6]: https://github.com/QingJ01/Pebble/compare/v0.1.5...v0.1.6
[0.1.5]: https://github.com/QingJ01/Pebble/compare/v0.1.4...v0.1.5
[0.1.4]: https://github.com/QingJ01/Pebble/compare/v0.1.3...v0.1.4
[0.1.3]: https://github.com/QingJ01/Pebble/compare/v0.1.2...v0.1.3
[0.1.2]: https://github.com/QingJ01/Pebble/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/QingJ01/Pebble/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/QingJ01/Pebble/compare/v0.0.9...v0.1.0
[0.0.9]: https://github.com/QingJ01/Pebble/compare/v0.0.8...v0.0.9
[0.0.8]: https://github.com/QingJ01/Pebble/compare/v0.0.7...v0.0.8
[0.0.7]: https://github.com/QingJ01/Pebble/compare/v0.0.6...v0.0.7
[0.0.6]: https://github.com/QingJ01/Pebble/compare/v0.0.5...v0.0.6
[0.0.5]: https://github.com/QingJ01/Pebble/compare/v0.0.4...v0.0.5
[0.0.4]: https://github.com/QingJ01/Pebble/compare/v0.0.3...v0.0.4
[0.0.3]: https://github.com/QingJ01/Pebble/compare/v0.0.2...v0.0.3
[0.0.2]: https://github.com/QingJ01/Pebble/compare/v0.0.1...v0.0.2
[0.0.1]: https://github.com/QingJ01/Pebble/releases/tag/v0.0.1
