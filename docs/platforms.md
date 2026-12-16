# Platforms and permissions

Freefall runs on macOS, Windows, and Linux. All coordinates are **global logical points** (HiDPI and multi-monitor aware).

## Permissions by OS

| Capability | macOS | Windows | Linux (X11) | Linux (Wayland) |
|------------|-------|---------|-----------|-----------------|
| Drive UI (a11y) | **Accessibility** (System Settings → Privacy) | UI Automation (usually automatic for standard apps) | **AT-SPI** (`gsettings` / desktop a11y ON) | AT-SPI where exposed; input often needs **libei** + portal |
| Screen capture | **Screen Recording** | Desktop capture APIs | X11 capture / portals | **XDG Desktop Portal** screenshot |
| Global hotkey | Accessibility-related input monitoring | RegisterHotKey | Desktop environment dependent | Compositor dependent |
| Microphone | mic permission for voice | mic permission | PipeWire/Pulse | Same |

Settings / onboarding shows live status from `Desktop::permissions()` and buttons to open system prompts via `request_permissions()`.

If accessibility is denied, Freefall still returns an **empty element list** plus a screenshot when allowed—not a hard crash—so you can fall back to vision-only models at Careful speed.

## macOS

- Grant **Accessibility** and **Screen Recording** for Freefall.
- Electron/Chromium apps sometimes need manual accessibility enabled; the desktop layer sets `AXManualAccessibility` where supported.
- **Unsigned builds:** Gatekeeper may block apps not notarized by Apple. Use **Open Anyway** in Privacy & Security after first launch attempt, or sign locally with your Developer ID.

## Windows

- UI Automation with cached requests for performance.
- Long text paste uses clipboard with restore.
- **SmartScreen** may warn on unsigned installers. Use **More info → Run anyway** only if you trust the build, or sign the installer yourself.

## Linux X11

- AT-SPI via `atspi`/DBus.
- App quality varies: some toolkits expose rich trees; others expose little—screenshots help.
- `gtk-launch` and fuzzy `.desktop` matching for **open app**.

## Linux Wayland (honest limits)

Wayland intentionally restricts global input and capture. Freefall uses:

- **enigo** with libei / Wayland features for pointer input where the compositor allows
- **xcap** portal capture for screenshots when available

Expect **partial** behavior:

- Session may need to approve **remote desktop** or **input capture** portals.
- Global **double-Escape** detection may miss keys the compositor does not expose to polling.
- Some compositors (wlroots-based, GNOME, KDE) behave differently; not every desktop is equally automatable.
- In-app **permission notes** list what the current session reported.

X11 session under Wayland (XWayland) does not magically grant full desktop control—prefer native X11 session if you need predictable automation today.

## Building from source

**Requirements**

- Rust (stable, workspace edition)
- Node.js + npm for `app/`
- Platform deps: see Tauri v2 docs for your OS (WebKitGTK on Linux, etc.)

**Steps**

```bash
git clone <repo>
cd freefall
cargo test --workspace          # Rust crates
cd app
npm install
npm run build                   # frontend typecheck/build
npm run tauri build             # full app bundles (heavy; matches CI)
```

Debug iteration without full bundling:

```bash
cd app && npm run tauri dev
```

**CI reference:** `.github/workflows/ci.yml` installs OS packages, runs `cargo test --workspace`, then `tauri build`, and uploads artifacts. `release.yml` on version tags creates draft release assets.

**Unsigned artifacts:** Local and CI builds are often **not** code-signed. See README for macOS/Windows first-run warnings.

## Tray and shortcuts

Default global shortcut: **⌘⇧Space** (macOS) / **Ctrl+Shift+Space** (elsewhere). Rebind in Settings. Tray icon can show/hide the pill and open Settings.

## Content protection

Pill and overlay windows opt into content protection so they are excluded from screenshots that other apps (and the model pipeline) take—reducing feedback loops where the agent photographs its own UI.