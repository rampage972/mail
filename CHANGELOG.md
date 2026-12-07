# Changelog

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
