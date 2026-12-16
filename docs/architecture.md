# Architecture

Freefall splits into three Rust crates and a Tauri app. Everything user-visible flows through a small typed protocol in `freefall_core::types`.

## Data flow

```mermaid
flowchart LR
  UI[Pill / Overlay / Settings]
  Agent[core Agent loop]
  Desktop[desktop native]
  LLM[Your model endpoint]

  UI -->|Command| Agent
  Agent -->|Event| UI
  Agent --> Desktop
  Desktop -->|Snapshot| Agent
  Agent -->|SSE stream| LLM
```

1. You send a **Say** (typed or final voice text) from the pill.
2. The agent takes a **snapshot** (accessibility tree ± JPEG screenshot).
3. The model streams a **line DSL**; each complete line becomes an **action** executed immediately while the rest of the stream continues.
4. The UI shows status, overlay motion, approvals, and transcripts via **events**.
5. Loop until **done**, **ask**, turn limit, stop, or user takeover.

## Snapshot

A snapshot includes:

- Focused app and window title
- Screen rectangle (global logical points, multi-monitor aware)
- Up to hundreds of UI elements (`id`, role, name, rect, …)
- Optional downscaled JPEG aligned to that screen

Element IDs are valid only for that snapshot. Clicks re-read position; missing elements error instead of clicking blindly.

## Action DSL

One verb per line, e.g. `click 12`, `type "hello"`, `key mod+s`, `open "Safari"`, `look`, `confirm "reason"`, `done "summary"`. Prose and code fences are ignored. `look` ends the model turn and forces a fresh screenshot on the next cycle (per speed mode).

Coordinates written as `@x,y` in model output are **image pixels**; the agent converts them to logical points using the screenshot scale.

## Agent loop behaviors

- **Streaming:** Actions run as soon as their newline arrives.
- **Settling:** After a batch, polls snapshots until two match (bounded wait); fastest mode uses a shorter cap.
- **Failure:** If an action fails, remaining lines in that batch are dropped; the model gets a new snapshot and error text.
- **Loops:** Same action batch on the same snapshot three times stops with an error.
- **Steering:** A new **Say** mid-task cancels the stream, adds your text to history, and continues the same task.
- **Partials:** Long voice partials may speculatively run only harmless `open` actions (debounced); full **Say** supersedes them.
- **Stop:** Checked before each action; stream cancelled; **Stopped** event emitted.

## Speed

`Speed` is not a separate model—it changes **when** screenshots are attached and **how long** the agent waits for UI stability:

| `Speed` | Images sent to the model | Settling |
|---------|---------------------------|----------|
| `fastest` | Usually accessibility text only; image if very few elements or repeated `look` | Shorter max wait |
| `default` | Image on first turn of a task and after each `look` | Full settle poll |
| `careful` | Image every turn | Full settle poll |

Models that reject vision payloads are retried without images and remembered for the session.

## UI mapping

| Core event | UI |
|------------|-----|
| `Action` + `rect` | Overlay cursor path, ripple |
| `Point` | Overlay circle + label |
| `Approval` | Pill card Allow / Don’t allow → `Command::Approve` |
| `Ask` / `Say` | Pill transcript / optional spoken reply |
| `Stopped` / `Done` / `Error` | Pill status |

Settings writes `Config` (provider, URLs, model, speed, confirm flag, voice options). Keys never sit in serde config on disk.

## Voice (optional)

`freefall_voice` captures mic audio, runs local Whisper for partial/final text, and can speak replies with OS voices while muting the mic. Model weights download once with progress shown in onboarding/settings.

## Testing

Core tests include parser chunking, safety classification tables, and a mock desktop + mock SSE server for the full loop (stream mid-flight actions, steering, stop, approval denial, stale elements). Desktop has pure helpers unit-tested; OS-specific code is checked on CI matrix builds.