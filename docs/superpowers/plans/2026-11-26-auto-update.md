# Auto-update (Sweep 1.1.0) — plan

Owner asked 2026-11-26: "yes add auto update". Ships as 1.1.0; 1.0.x users install 1.1.0 by hand once, later versions update themselves.

## Behaviour

- Sweep checks GitHub for a newer release 30 s after it starts and then every 24 h while running (window open or not). Checking is silent; failures (offline, GitHub down) are ignored and retried at the next check.
- When an update is found:
  - Sidebar: a line above Settings, "Update 1.1.1 available" with an **Install** button. Collapsed rail: an icon button with that text as its name.
  - Once per version, if the window is hidden, a toast: "Sweep 1.1.1 is available. Open Sweep to install it." (clicking opens the window). Not repeated for the same version.
- **Install**: disabled while a scan or clean runs ("Install after the clean finishes" in its title). Otherwise downloads with progress in the same line ("Downloading 42%"), then runs the installer (passive mode: progress bar, no questions) which closes Sweep and starts the new version. A failed download/verify shows "Update failed: <reason>" with Retry.
- Settings → App: "Sweep <version>" plus **Check for updates** (shows "Checking…", "Up to date", the found version, or the error) and a switch **Check for updates automatically** (default on; stored in localStorage `sweep.autoUpdate`; off = no timed checks, manual still works).
- Nothing installs without the user pressing Install. Never during a clean.

## Security

- Updates are signed with a Tauri updater key (minisign). The public key is in `tauri.conf.json`; the updater refuses anything not signed by it. The private key is generated locally, stored at `%USERPROFILE%\.tauri\sweep-updater.key` (outside the repo), and added to the repo's GitHub Actions secrets as `TAURI_SIGNING_PRIVATE_KEY` (empty password, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` = ""). Owner must back the key up: losing it means existing installs can never update again.
- Endpoint: `https://github.com/patt-rick/storage-analyzer/releases/latest/download/latest.json` (HTTPS, GitHub).

## Code

- `src-tauri/Cargo.toml`: `tauri-plugin-updater = "2"`, `tauri-plugin-process = "2"` (relaunch not needed on Windows: the installer restarts the app; process kept only if needed — prefer without).
- `src-tauri/src/lib.rs`: `.plugin(tauri_plugin_updater::Builder::new().build())`.
- `capabilities/default.json`: `updater:default`.
- `tauri.conf.json`: `bundle.createUpdaterArtifacts: true`; `plugins.updater: { pubkey, endpoints: [..], windows: { installMode: "passive" } }`; version 1.1.0 (+ package.json, package-lock, Cargo.toml/lock).
- `package.json`: `@tauri-apps/plugin-updater`.
- `src/update/useUpdater.ts`: state machine `idle | checking | upToDate | available{update} | downloading{pct} | installing | error{msg, phase}`; `check(manual)`, `install()`; timers (30 s, 24 h) when auto on; guards against overlapping checks; toast once per version via existing notification path (frontend `@tauri-apps/plugin-notification`? Sweep's toasts come from Rust `toast.rs`; add a tiny command `notify_update(version)` that calls the existing toast helper only when the window is hidden).
- `src/components/UpdateBanner.tsx` in the Sidebar; Settings App section gets `UpdateSettings`.
- App: one `useUpdater` instance at App level, passed to Sidebar and SettingsPage; `busy` from Clean status.
- `.github/workflows/release.yml`: pass `TAURI_SIGNING_PRIVATE_KEY` / `_PASSWORD` env from secrets; tauri-action then uploads `.sig` files and `latest.json` (its `includeUpdaterJson` default).
- README: "Updates" section. CHANGELOG 1.1.0.

## Tests

- `useUpdater` with a mocked `check()`: auto timers (fake timers) check at 30 s and 24 h; auto off → no timed check; manual check states; overlapping checks collapse; install refused while busy; progress events update pct; errors surface; toast asked once per version.
- UpdateBanner/Settings render states; Install disabled when busy.
- Rust: plugin registered (compile), `notify_update` only toasts when hidden (unit-test the decision fn).

## Verify

tsc, vitest, cargo test, clippy, `tauri build` locally with the key in env to confirm `.sig` + updater artifacts are produced. After release 1.1.0, confirm `latest.json` is attached. Full end-to-end (1.1.0 → 1.1.1) can only be tested with a later release; note it.
