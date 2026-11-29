# Porthole

- Use Context7 for dependency documentation and check APIs against the versions in the lockfiles.
- The React and TypeScript frontend lives in `src`. The Rust and Tauri backend lives in `src-tauri`. Keep connection profiles and command payloads compatible across both layers and with older saved profiles.
- See `CONTRIBUTING.md` for environment setup, the Docker database fixtures, and release procedures. Use `npm run tauri dev` for the desktop app and `npm run dev` with `/?mock` for frontend work.
- Run `npm test`, both TypeScript checks from `CONTRIBUTING.md`, and the relevant Cargo tests. Use the manual checklist for macOS windows, dialogs, and Keychain behavior.
- Store passwords and passphrases in macOS Keychain. Keep secrets out of profile JSON, logs, and Git. Preserve the read-only and Production write-confirmation behavior when changing connections or query execution.
- Follow the [feature delivery and release process](CONTRIBUTING.md#feature-delivery) for each feature. Run `scripts/audit-public.sh` before publishing the repository or a release.
