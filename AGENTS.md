# RgMail maintenance

This is the current Windows Rust/egui application. The legacy sibling `Mail`
directory only forwards run/build scripts here. Keep account data and Windows
Credential Manager entries outside Git; never commit target/, dist/, .env or tokens.

For every user-visible update:

1. Increase the numeric package version in Cargo.toml and regenerate Cargo.lock.
2. Add a concise entry to CHANGELOG.md describing the final behavior.
3. Run cargo fmt --check, cargo test --locked, and cargo clippy --locked -- -D warnings.
4. Build release and run the relevant synthetic UI checks. Never delete/send real
   email as a test. Preview mode must not check/download updates or alter settings.
5. Commit source and push main when the user has authorized publishing. The Windows
   release workflow publishes a new GitHub Release for each new package version.

The updater consumes stable releases from rampage972/mail. Preserve the release
asset names rgmail-windows-x86_64.exe and rgmail-windows-x86_64.exe.sha256.
Do not replace an already published version's binary; bump the version instead.
Keep HTTPS, checksum verification, backup/rollback and draft protection intact.
