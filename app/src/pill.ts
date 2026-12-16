import { call, h, icon, on, problem, type AgentEvent, type Settings, type Speed, type VoiceEvent } from "./bridge";
import { getCurrentWindow } from "@tauri-apps/api/window";

const MIC = '<rect x="7.2" y="2.5" width="5.6" height="9.5" rx="2.8"/><path d="M4.2 9.5a5.8 5.8 0 0 0 11.6 0M10 15.3v2.4"/>';
const GEAR = '<path d="M3 6h8M15 6h2M3 14h2M9 14h8"/><circle cx="13" cy="6" r="2"/><circle cx="7" cy="14" r="2"/>';
const STOP = '<rect x="5.5" y="5.5" width="9" height="9" rx="1.5" fill="currentColor"/>';
const GRIP = '<path d="M8 6v.01M12 6v.01M8 10v.01M12 10v.01M8 14v.01M12 14v.01" stroke-width="2"/>';

let settings = await call<Settings>("get_settings");
let running = false;
let mic = false;
let perf = "";

const input = h("input", { placeholder: "What should I do?", "aria-label": "Instruction", autofocus: true, spellcheck: false });
const micBtn = h("button", { className: "ic mic", title: "Use voice", "aria-label": "Use voice", "aria-pressed": false, onclick: () => setMic(!mic) }, icon(MIC));
const stopBtn = h("button", { className: "ic stop", hidden: true, title: "Stop (Esc twice)", "aria-label": "Stop", onclick: () => void call("stop") }, icon(STOP));
const speed = h("select", { "aria-label": "Speed", title: "Speed", onchange: () => void call("set_speed", { speed: speed.value as Speed }).catch(fail) },
  h("option", { value: "careful" }, "Careful"), h("option", { value: "default" }, "Default"), h("option", { value: "fastest" }, "Fastest"));
const top = h("div", { "aria-live": "polite" });
const busy = h("div", { className: "busy", hidden: true });
const grip = h("div", { className: "grip", title: "Drag to move", onmousedown: () => void getCurrentWindow().startDragging() }, icon(GRIP));
const app = document.getElementById("app")!;
app.append(h("section", { className: "pill" }, top, h("div", { className: "bar" }, grip, input, speed, micBtn,
  h("button", { className: "ic", title: "Settings", "aria-label": "Settings", onclick: () => void call("open_settings") }, icon(GEAR)), stopBtn), busy));
speed.value = settings.speed;
new ResizeObserver(() => void call("resize_pill", { height: Math.ceil(app.getBoundingClientRect().height) })).observe(app);

const note = (text: string, kind = "", aside = "") => top.replaceChildren(h("div", { className: `note ${kind}` }, h("p", {}, text), aside && h("small", {}, aside)));
const fail = (e: unknown) => { setRunning(false); note(problem(e), "error"); };
function setRunning(v: boolean) {
  running = v;
  stopBtn.hidden = !v;
  busy.hidden = !v;
  input.placeholder = v ? "Add or change something" : "What should I do?";
}

async function setMic(want: boolean) {
  try { mic = await call<boolean>("set_mic", { on: want }); } catch (e) { mic = false; note(problem(e), "error"); }
  micBtn.setAttribute("aria-pressed", String(mic));
  micBtn.title = mic ? "Stop listening" : "Use voice";
  micBtn.setAttribute("aria-label", micBtn.title);
}

async function submit() {
  const text = input.value.trim();
  if (!text) return;
  input.value = "";
  perf = "";
  setRunning(true);
  note(text, "quiet");
  try { await call("say", { text }); } catch (e) { input.value = text; fail(e); }
}

const QUESTIONS: Record<string, string> = {
  "confirmation required": "Allow this action?",
  "terminal command": "Allow a terminal command?",
  "purchase or payment": "Allow a purchase or payment?",
  "delete or overwrite": "Allow deleting or overwriting?",
  "permission or security setting": "Allow a permission or security change?",
};
for (const r of ["typing into a password field", "sending a message", "signing out", "posting"]) QUESTIONS[r] = `Allow ${r}?`;

function approval(id: number, reason: string, action: Record<string, unknown> | null) {
  const reply = (allow: boolean) => { top.replaceChildren(); void call("approve", { id, allow }); };
  const question = QUESTIONS[reason] ?? reason;
  const typed = action && typeof action.text === "string" ? `Types: ${action.text}` : "Freefall is waiting for you before it does this.";
  top.replaceChildren(h("div", { className: "approval", role: "alertdialog", "aria-label": question },
    h("h1", {}, question), h("p", {}, typed),
    h("div", {}, h("button", { onclick: () => reply(false) }, "Don't allow"), h("button", { className: "primary", onclick: () => reply(true) }, "Allow"))));
}

on<AgentEvent>("agent", (e) => {
  switch (e.type) {
    case "status": setRunning(e.status !== "idle"); break;
    case "action": note(e.label, "quiet"); break;
    case "point": note(e.label); break;
    case "say": note(e.text); break;
    case "ask": setRunning(false); note(e.question); input.placeholder = "Your answer"; input.focus(); break;
    case "approval": approval(e.id, e.reason, e.action); break;
    case "metrics": perf = `${e.actions} ${e.actions === 1 ? "action" : "actions"}, ${(e.elapsed_ms / 1000).toFixed(1)} s`; break;
    case "done": setRunning(false); note(e.summary || "Done", "", perf); break;
    case "stopped": setRunning(false); note(e.reason || "Stopped", "quiet"); break;
    case "error": fail(e.message); break;
  }
});
on<VoiceEvent>("voice", (e) => {
  if (e.type === "level") micBtn.style.setProperty("--level", String(Math.min(1, e.value * 8)));
  else if (e.type === "partial") input.value = e.text;
  else if (e.type === "final") { input.value = ""; note(e.text, "quiet"); }
  else note(e.text, "error");
});
on<Settings>("settings", (s) => { settings = s; speed.value = s.speed; if (!s.voice && mic) void setMic(false); micBtn.hidden = !s.voice; });
on("shown", async () => { input.focus(); if (settings.voice && !mic && await call<boolean>("voice_ready")) void setMic(true); });
on("hidden", () => { if (mic) void setMic(false); });
micBtn.hidden = !settings.voice;

input.addEventListener("keydown", (e) => {
  if (e.key === "Enter" && !e.isComposing) void submit();
  if (e.key === "Escape") { if (running) void call("stop"); else if (input.value) input.value = ""; else if (top.childElementCount) top.replaceChildren(); else void call("hide_pill"); }
});
input.focus();
