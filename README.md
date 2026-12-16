# Freefall

Freefall is an open-source (MIT), cross-platform desktop agent. You speak or type what you want done; it reads the screen, plans steps with a language model, and drives the mouse and keyboard in real time. Independent project—original name, code, and UI.

## What you see

Two windows stay out of your way:

1. **Pill** — Frameless bar at the bottom center: text field, mic (with live level), stop, status, transcript, last action, speed picker, and an approval card (Allow / Don’t allow) when a risky step needs you. Drag to reposition. Toggle with **⌘⇧Space** (macOS) or **Ctrl+Shift+Space** (Windows/Linux), or from the tray menu.
2. **Overlay** — Full-screen, transparent, click-through, unfocusable: animated cursor to each target, click ripple, circle and label for “point” actions. It does not steal focus from the app you are using.

**Settings** is a separate window (also first-run onboarding): provider, model, test connection, speed, confirmations, voice, hotkey, permissions with live status, and optional Whisper model download.

**Stop or take over:** Stop in the pill, press **Escape twice** quickly, or move the mouse yourself. The agent cancels the current stream and hands control back.

## Install

**macOS and Linux**

```sh
curl -fsSL https://arjunkshah12345-hash.github.io/freefall-site/install.sh | sh
```

**Windows** (PowerShell)

```powershell
irm https://arjunkshah12345-hash.github.io/freefall-site/install.ps1 | iex
```

Both scripts check the download against the release's checksums, and both are short enough to [read first](scripts). Or download an installer from the [latest release](https://github.com/arjunkshah12345-hash/freefall/releases/latest): macOS `.dmg` for Apple silicon or Intel, Windows setup or `.msi`, Linux `.deb` or AppImage. Linux builds need glibc 2.39 or later (Ubuntu 24.04, Fedora 40).

**The builds are not signed by Apple or Microsoft.** If you download with a browser, macOS blocks the first launch until you choose **System Settings → Privacy & Security → Open Anyway**, and Windows SmartScreen needs **More info → Run anyway**. The macOS install command above does not trigger that warning. After an update, macOS may ask for the Accessibility and Screen Recording permissions again.

**From source:** See [docs/platforms.md](docs/platforms.md#building-from-source).

## Free local setup (Ollama)

1. Install [Ollama](https://ollama.com) and pull a vision-capable model, e.g. `ollama pull qwen3-vl:8b`.
2. Open Freefall; onboarding walks through permissions and provider choice. Pick **Ollama (local)**.
3. Base URL: `http://127.0.0.1:11434/v1` (default). Choose a model; **Test** should reply with `ok`.
4. No API key needed for local inference.

Use the largest model your computer runs well. In our CI test, `qwen2.5:7b` and `qwen3-vl:4b-instruct` filled in a form correctly but then clicked OK in an unrelated window instead of stopping. With small models, turn on **Ask before every action**.

Hosted APIs (Anthropic, compatible chat endpoints, etc.) are configured in Settings—see [docs/providers.md](docs/providers.md). API keys are stored in the OS keychain, not in config files.

## Speed modes

Speed trades screenshot use and how long Freefall waits for the UI to settle after each batch of actions:

| Mode | Screenshots | Settling after actions |
|------|-------------|-------------------------|
| **Fastest** | Accessibility text only unless few elements on screen or the model requests `look` twice | Shorter wait |
| **Default** | Image on first turn and after each `look` | Standard poll until UI stable |
| **Careful** | Image every turn | Standard |

Change speed from the pill picker anytime. Details: [docs/architecture.md](docs/architecture.md#speed).

## Safety

Sensitive actions (send/post, pay, delete, permission changes, terminal runs, password fields, and more) can pause for approval in the pill. Optional “confirm all actions” mode gates every click and key. See [docs/safety.md](docs/safety.md).

## Platform support

| Platform | Support | Notes |
|----------|---------|-------|
| macOS | Early | Needs Accessibility and Screen Recording permission |
| Windows | Early | UI Automation |
| Linux X11 | Early | AT-SPI; what apps expose varies |
| Linux Wayland | Partial | Portals and compositor limits—[docs/platforms.md](docs/platforms.md) |

CI starts the built app on all three systems and has the agent fill in a real dialog on each (X11 on Linux). Wayland is not tested.

## Privacy

- No telemetry or third-party analytics.
- Keys in the OS keychain only; not in JSON config or logs.
- Local action log, viewable and clearable in Settings.
- Pill and overlay use content protection so they are excluded from most screen capture sent to the model.
- Screenshots and accessibility text go to **your** chosen model endpoint (local or cloud)—review provider policies if you use a hosted API.

## Documentation

- [Architecture](docs/architecture.md)
- [Providers](docs/providers.md)
- [Platforms & permissions](docs/platforms.md)
- [Safety](docs/safety.md)
- [Contributing](CONTRIBUTING.md)
- [Security](SECURITY.md)

## Development

```bash
cargo test --workspace
cd app && npm install && npm run build && npm run typecheck
```

Full desktop app linking is exercised in CI (`tauri build`). See CONTRIBUTING.md.

## License

MIT — Copyright (c) 2026 Freefall contributors. See [LICENSE](LICENSE).