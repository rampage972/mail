# Changelog

## 0.2.9

- Keep the folder sidebar stable after toggling it and restore the last expanded width.
- Check for updates from the Windows tray menu and show the result in application settings.

## 0.2.8

- Clear the reader immediately when switching messages and show only the latest selection after loading.
- Drag the folder sidebar edge to resize or collapse it, or use the arrow to toggle it.

## 0.2.7

- Add Cc and private Bcc recipients, including multiple addresses and recipient validation.
- Attach multiple files with a native file picker; show filenames, sizes and removal controls with an 18 MiB total limit.
- Send UTF-8 MIME messages with exact attachment bytes, preserve drafts on failure and protect all draft fields during updates.

## 0.2.6

- Save successful SMTP submissions into the server Sent folder, preferring its special-use flag and preserving the exact submitted MIME message.
- Refresh Sent caches immediately; deduplicate by Message-ID and retry only failed Sent archival from a private account-scoped local journal, never SMTP delivery.
- Show a version-update card while running in the background, linking directly to application update settings.


## 0.2.5

- Fit smaller notification cards to their actual text height and show a two-line message excerpt with ellipsis.
- Read only a bounded message prefix with BODY.PEEK for new-mail excerpts; keep unread state intact.
- Correct valid UTF-8 text in messages with missing or incorrectly declared Western charsets.
- Show unread counts on the tray badge (up to 99+) while keeping the mail icon visible.
- Click an attachment filename to save a unique copy to Downloads/RgMail and open it with Windows; retain the separate Save As action.


## 0.2.4

- Close to the notification area without an open taskbar window; restore from the tray or a second launch, and start background sessions hidden.
- Show compact, non-activating corner cards with sender, subject, account and grouped new-mail counts; auto-dismiss, allow dismissal, and open the matching message on click.
- Fetch notification header details without downloading bodies, suppress old mail at startup and preserve drafts while the window is hidden.


## 0.2.3

- Move dragged/selected messages to the destination folder and remove them from the source and its cache after server confirmation.
- Show server-reported mailbox storage, remaining space and usage in the sidebar, with explicit unavailable states.
- Set per-window taskbar identity, executable icon resource and relaunch metadata for portable launches from dist/RgMail.


## 0.2.2

- Preload mailbox lists in the background and switch cached folders without repeated update notices.
- Add visible sidebar button feedback and larger, wrapping selection actions.
- Correct the VNPT SMTP preset to email.vnpt.vn and replace oversized unread numerals with a red badge.
- Drag one or multiple selected messages onto a sidebar folder to apply it as an IMAP label (copy, retaining originals); also offer a label menu.

## 0.2.1

- Support private GitHub release downloads through the authenticated assets API.
- Store optional read-only update tokens separately in Windows Credential Manager;
  show an explicit authentication error instead of incorrectly reporting no update.

## 0.2.0

- Check GitHub Releases on startup and every six hours, with manual checks in Settings.
- Download and verify Windows updates with SHA-256, retain the previous executable,
  and restart after the user chooses to update and finishes any unsent draft.
- Publish Windows release binaries and checksums automatically when main receives
  a new package version.
- Includes the compact reader, HTML rendering fix, readable fonts, folder tree,
  attachment saving, and moving/deleting selected mail with permanent-delete confirmation.
