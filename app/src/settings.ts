import { call, h, on, problem, type LogEntry, type Permissions, type Settings, type Speed } from "./bridge";

const PRESETS: Record<string, { name: string; url: string; key: boolean }> = {
  ollama: { name: "Ollama (free, on this computer)", url: "http://127.0.0.1:11434/v1", key: false },
  openai: { name: "OpenAI", url: "https://api.openai.com/v1", key: true },
  anthropic: { name: "Anthropic", url: "https://api.anthropic.com", key: true },
  gemini: { name: "Google Gemini", url: "https://generativelanguage.googleapis.com/v1beta/openai", key: true },
  groq: { name: "Groq", url: "https://api.groq.com/openai/v1", key: true },
  openrouter: { name: "OpenRouter", url: "https://openrouter.ai/api/v1", key: true },
  custom: { name: "Other (OpenAI-compatible)", url: "", key: true },
};

let s = await call<Settings>("get_settings");
const os = await call<string>("platform");
const first = !s.onboarded;
const status = h("p", { role: "status" });
const say = (text: string, bad = false) => { status.textContent = text; status.className = bad ? "bad" : ""; };

async function save(patch: Partial<Settings>): Promise<boolean> {
  const next = { ...s, ...patch };
  try { await call("save_settings", { settings: next }); s = next; say(""); return true; } catch (e) { say(problem(e), true); return false; }
}
let ids = 0;
function row(title: string, hint: string | Node, control: HTMLElement) {
  control.id ||= `c${++ids}`;
  const small = typeof hint === "string" ? h("small", {}, hint) : hint;
  return h("div", { className: "row" }, h("label", { htmlFor: control.id }, title, hint && small), control);
}
const check = (key: "confirm_all" | "voice" | "spoken_replies") =>
  h("input", { type: "checkbox", checked: s[key], onchange: async (e: Event) => { const el = e.target as HTMLInputElement; if (!await save({ [key]: el.checked })) el.checked = s[key]; } });
const section = (title: string, ...rows: HTMLElement[]) => h("section", {}, h("h2", {}, title), h("div", { className: "group" }, ...rows));

// Model
const preset = h("select", {}, ...Object.entries(PRESETS).map(([v, p]) => h("option", { value: v }, p.name)));
const url = h("input", { type: "url", spellcheck: false });
const key = h("input", { type: "password", autocomplete: "off" });
const models = h("datalist", { id: "models" });
const model = h("input", { spellcheck: false, placeholder: "Choose or type a name" });
model.setAttribute("list", "models");
const modelHint = h("small");
const test = h("button", {}, "Test");
const testHint = h("small", {}, "Sends one short message to the model.");
const urlRow = row("Address", "", url), keyRow = row("API key", "Kept in your system's keychain.", key);

async function loadModels() {
  models.replaceChildren();
  try {
    const list = await call<string[]>("list_models");
    models.replaceChildren(...list.map((value) => h("option", { value })));
    modelHint.className = "";
    modelHint.textContent = list.length ? `${list.length} available. Pick one that can read images.` : "No models installed yet.";
    if (!list.length && s.preset === "ollama") modelHint.append(" Run ", h("code", {}, "ollama pull qwen3-vl:8b"));
  } catch (e) {
    modelHint.className = "bad";
    if (s.preset === "ollama") modelHint.replaceChildren("Ollama isn't running. Install it from ollama.com, then run ", h("code", {}, "ollama pull qwen3-vl:8b"));
    else if (PRESETS[s.preset].key && !await call<boolean>("has_key", { preset: s.preset })) { modelHint.className = ""; modelHint.textContent = "Add your API key to see the models."; }
    else modelHint.textContent = problem(e).slice(0, 200);
  }
}
async function showPreset() {
  preset.value = s.preset; url.value = s.base_url; model.value = s.model; key.value = "";
  urlRow.hidden = s.preset !== "custom" && s.preset !== "ollama";
  keyRow.hidden = !PRESETS[s.preset].key;
  key.placeholder = await call<boolean>("has_key", { preset: s.preset }) ? "Saved" : "Paste your key";
  await loadModels();
}
preset.onchange = async () => { await save({ preset: preset.value, base_url: PRESETS[preset.value].url, model: "" }); await showPreset(); };
url.onchange = async () => { await save({ base_url: url.value.trim() }); await loadModels(); };
model.onchange = () => void save({ model: model.value.trim() });
key.onchange = async () => { try { await call("set_key", { preset: s.preset, key: key.value }); await showPreset(); } catch (e) { say(problem(e), true); } };
test.onclick = async () => {
  test.disabled = true; testHint.className = ""; testHint.textContent = "Waiting for a reply…";
  try { testHint.textContent = `Works. Replied in ${((await call<number>("test_model")) / 1000).toFixed(1)} s.`; testHint.className = "ok"; }
  catch (e) { testHint.textContent = problem(e).slice(0, 300); testHint.className = "bad"; }
  test.disabled = false;
};

// Permissions (polled: the OS never tells us when they change)
const perms = h("div", { className: "group" });
let seen = "";
async function loadPerms() {
  const p = await call<Permissions>("permissions");
  if (JSON.stringify(p) === seen) return;
  seen = JSON.stringify(p);
  const line = (name: string, why: string, ok: boolean) => h("div", { className: "row" }, h("div", {}, name, h("small", {}, why)),
    ok ? h("span", { className: "ok" }, "Allowed") : h("button", { onclick: () => void call("request_permissions") }, "Allow…"));
  perms.replaceChildren(
    line("Control your computer", os === "macos" ? "Accessibility, in Privacy & Security. Lets Freefall read buttons, click and type." : "Lets Freefall read buttons, click and type.", p.accessibility),
    line("See your screen", os === "macos" ? "Screen Recording. Freefall may need a restart after you allow it." : "Used when an app's controls can't be read directly.", p.screen),
    ...p.notes.map((n) => h("div", { className: "row" }, h("div", {}, h("small", {}, n)))));
}

// Voice
const dl = h("div");
async function loadVoice() {
  if (await call<boolean>("voice_ready")) return dl.replaceChildren(h("span", { className: "ok" }, "Installed"));
  const bar = h("progress", { max: 100, value: 0, hidden: true, "aria-label": "Download progress" });
  const btn = h("button", { onclick: async () => {
    btn.hidden = true; bar.hidden = false;
    try { await call("download_voice"); await loadVoice(); } catch (e) { btn.hidden = false; bar.hidden = true; say(problem(e), true); }
  } }, "Download (148 MB)");
  on<number>("voice-download", (v) => { bar.value = v; });
  dl.replaceChildren(btn, bar);
}

const speed = h("select", { onchange: () => void save({ speed: speed.value as Speed }) },
  h("option", { value: "careful" }, "Careful: looks at the screen every step"), h("option", { value: "default" }, "Default"), h("option", { value: "fastest" }, "Fastest: skips screenshots when it can"));
speed.value = s.speed;
const hotkey = h("input", { value: s.hotkey, spellcheck: false, onchange: async () => { if (!await save({ hotkey: hotkey.value.trim() })) hotkey.value = s.hotkey; } });

// Activity
const log = h("div", { className: "log" });
async function loadLog() {
  const list = await call<LogEntry[]>("get_log");
  log.replaceChildren(...(list.length ? list.slice(-300).reverse().map((e) => h("div", {}, h("span", {}, new Date(e.at_ms).toLocaleTimeString()), h("span", {}, e.kind), e.detail)) : ["Nothing yet. Cleared when you quit."]));
}

const done = h("button", { className: "primary", onclick: async () => { if (!s.model) return say("Choose a model first.", true); if (await save({ onboarded: true })) location.reload(); } }, "Finish setup");
document.getElementById("app")!.append(
  h("h1", {}, first ? "Set up Freefall" : "Settings"),
  first ? h("p", {}, "Tell your computer what to do by speaking or typing. Give it access, then pick a model to run it.") : "",
  h("section", {}, h("h2", {}, "Access"), perms),
  section("Model", row("Provider", "", preset), urlRow, keyRow, row("Model", modelHint, model), row("Check connection", testHint, test)),
  section("Voice", row("Listen for instructions", "Transcribed on this computer.", check("voice")),
    h("div", { className: "row" }, h("div", {}, "Speech model", h("small", {}, "Needed once for voice.")), dl),
    row("Speak replies aloud", "", check("spoken_replies"))),
  section("Control", row("Speed", "", speed),
    row("Ask before every action", "Sending, paying, deleting and similar actions always ask first.", check("confirm_all")),
    row("Shortcut", "Shows or hides Freefall.", hotkey)),
  first ? "" : h("section", {}, h("h2", {}, "Activity"), h("div", { className: "group" }, log,
    h("div", { className: "row" }, h("div", {}, h("small", {}, "Stays on this computer.")), h("button", { onclick: async () => { await call("clear_log"); await loadLog(); } }, "Clear")))),
  h("footer", {}, status, first ? done : ""));
document.body.append(models);
void loadPerms(); void showPreset(); void loadVoice(); void loadLog();
setInterval(() => { if (!document.hidden) { void loadPerms(); if (!first) void loadLog(); } }, 1500);
