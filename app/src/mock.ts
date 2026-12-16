import type { Settings } from "./bridge";
const subs: Record<string, ((p: unknown) => void)[]> = {};
export const on = (n: string, f: (p: unknown) => void) => { (subs[n] ??= []).push(f); };
const emit = (n: string, p: unknown) => subs[n]?.forEach((f) => f(p));
const q = new URLSearchParams(location.search);
let settings: Settings = { preset: "ollama", base_url: "http://127.0.0.1:11434/v1", model: "qwen3-vl:8b", speed: "default", confirm_all: false, voice: true, spoken_replies: false, hotkey: "CmdOrCtrl+Shift+Space", onboarded: !q.has("setup") };
const agent = (type: string, rest = {}) => emit("agent", { type, ...rest });
const states: Record<string, () => void> = {
  acting: () => { agent("status", { status: "acting" }); agent("action", { label: 'click "New message"' }); },
  approval: () => { agent("status", { status: "waiting" }); agent("approval", { id: 1, reason: "Sends a message", action: { kind: "click" } }); },
  ask: () => agent("ask", { question: "Two people named Sam are in your contacts. Sam Ortiz or Sam Lee?" }),
  done: () => { agent("metrics", { actions: 9, elapsed_ms: 6200, first_action_ms: 480 }); agent("done", { summary: "Draft to Sam is ready in Mail." }); },
  error: () => agent("error", { message: "Can't reach Ollama at 127.0.0.1:11434. Is it running?" }),
  voice: () => { void call("set_mic", { on: true }); emit("voice", { type: "level", value: 0.2 }); emit("voice", { type: "partial", text: "Open Mail and write to Sam about" }); },
};
setTimeout(() => {
  states[q.get("state") ?? ""]?.();
  const m = { x: 420, y: 260, w: 110, h: 30, label: 'click "New message"' };
  emit("mark", { kind: q.get("kind") ?? "act", ...m });
}, 300);
export async function call(cmd: string, a: Record<string, unknown> = {}): Promise<unknown> {
  switch (cmd) {
    case "get_settings": return settings;
    case "save_settings": settings = a.settings as Settings; return;
    case "list_models": return ["qwen3-vl:8b", "qwen3-vl:4b", "gemma3:12b"];
    case "test_model": return 412;
    case "permissions": return { accessibility: true, screen: false, notes: [] };
    case "has_key": case "voice_ready": return false;
    case "set_mic": return a.on;
    case "platform": return q.get("os") ?? "macos";
    case "get_log": return [{ at_ms: Date.now(), kind: "you", detail: "Open Mail and write to Sam" }, { at_ms: Date.now(), kind: "action", detail: 'open "Mail"' }];
    case "download_voice": for (let i = 0; i <= 100; i += 10) { emit("voice-download", i); await new Promise((r) => setTimeout(r, 80)); } return;
    case "say": states.acting(); setTimeout(states.done, 1500); return;
    case "stop": agent("stopped", { reason: "Stopped" }); return;
  }
}
