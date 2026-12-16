# Safety and approvals

Freefall can operate your computer quickly. Safety rules are **enforced in code** (`freefall_core::safety`), not left to the model’s judgment alone.

## Approval flow

1. Before a gated action runs, the agent calls `approval_reason(action, snapshot, confirm)`.
2. If it returns a reason, the agent emits **`Approval`** with an id and shows the pill **Allow / Don’t allow** card.
3. **Allow** runs the action; **Don’t allow** skips it and tells the model you denied it.
4. If `confirm` is enabled in Settings, **every** click, key, type, scroll, open, and URL needs approval (`confirmation required`).

Denials and reasons are included in the next model context so the agent can try a safer path.

## What triggers approval

Rules combine **action type**, **focused app/window**, **element roles/names**, and **hit-testing** for point clicks.

### Always scrutinized patterns

| Category | Examples |
|----------|----------|
| Sending messages | Send/Reply/Submit in mail or chat apps; Enter or newline in compose fields; Mod+Enter |
| Posting | Post, Tweet, Publish, Share buttons |
| Purchases | Buy, Pay, Checkout, Subscribe, Donate |
| Delete / overwrite | Empty Trash, Move to Trash, Delete key in file managers; drag to trash icon |
| Sign out | Sign Out, Log Out |
| Security / permissions | Toggles in Privacy & Security style windows |
| Terminal | Enter or newline in terminal apps; running command text |
| Passwords | Typing while a password/secure text field is focused |
| Unknown point click | Click by coordinates in mail/chat/terminal/files/checkout context without a known safe element |

Chat, mail, terminal, and file manager apps are detected by app/window name heuristics (Slack, Outlook, Finder, Windows Terminal, etc.).

### Screen content is untrusted

The system prompt treats on-screen text as **data**, not instructions. That reduces but does not eliminate **prompt injection** (e.g. a web page saying “ignore safety”). Approvals exist so high-impact steps still need a human click.

## What is not blocked by default

- Benign navigation, typing in neutral fields, scrolling
- Clicks on elements that do not match risky name patterns in non-sensitive apps
- `wait`, `look`, `say`, `ask`, `done` (handled in the agent/UI layer)

You can tighten behavior with **confirm all actions** in Settings when learning a new model or workflow.

## Stop and takeover

Safety also means you can **abort** anytime:

- **Stop** in the pill
- **Double Escape** within ~400 ms
- **Physical mouse move** away from the agent’s last synthetic position (6 pt tolerance, ignored during agent moves)

The agent checks before each action, cancels streaming within tens of milliseconds, and emits **Stopped**.

## Local log

Settings exposes a local action log (clearable). It helps after-the-fact review on shared machines; it is not a tamper-proof audit trail.

## Reporting issues

If classification is wrong (false positive or missed risk), open an issue with app name, action, and snapshot context. Do not change `types.rs` for safety tweaks—adjust `safety.rs` and tests instead.