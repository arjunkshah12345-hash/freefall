import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export type Speed = "careful" | "default" | "fastest";
export interface Settings {
  preset: string; base_url: string; model: string; speed: Speed; confirm_all: boolean;
  voice: boolean; spoken_replies: boolean; hotkey: string; onboarded: boolean;
}
export interface Permissions { accessibility: boolean; screen: boolean; notes: string[] }
export interface LogEntry { at_ms: number; kind: string; detail: string }
export type AgentEvent =
  | { type: "status"; status: "idle" | "thinking" | "acting" | "waiting" }
  | { type: "action"; label: string } | { type: "point"; label: string }
  | { type: "say"; text: string } | { type: "ask"; question: string }
  | { type: "approval"; id: number; reason: string; action: Record<string, unknown> | null }
  | { type: "stopped"; reason: string } | { type: "done"; summary: string } | { type: "error"; message: string }
  | { type: "metrics"; actions: number; elapsed_ms: number; first_action_ms: number | null };
export type VoiceEvent = { type: "level"; value: number } | { type: "partial" | "final" | "error"; text: string };

// `npm run dev` in a normal browser uses a scripted backend, for working on the UI without the app.
const mock = import.meta.env.DEV && !("__TAURI_INTERNALS__" in window) ? await import("./mock") : null;

export const call = <T = void>(cmd: string, args?: Record<string, unknown>): Promise<T> =>
  mock ? (mock.call(cmd, args) as Promise<T>) : invoke<T>(cmd, args);
export const on = <T>(name: string, fn: (payload: T) => void): void => {
  if (mock) mock.on(name, fn as (p: unknown) => void);
  else void listen<T>(name, (e) => fn(e.payload));
};

type Child = Node | string | null | false;
/** Text always goes in as text nodes: labels come from whatever is on screen, so never as HTML. */
export function h<K extends keyof HTMLElementTagNameMap>(tag: K, props: Partial<HTMLElementTagNameMap[K]> & Record<string, unknown> = {}, ...kids: Child[]): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (k.includes("-") || k === "role") el.setAttribute(k, String(v));
    else (el as unknown as Record<string, unknown>)[k] = v;
  }
  el.append(...kids.filter((k): k is Node | string => k !== null && k !== false));
  return el;
}
export function icon(paths: string): SVGSVGElement {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  for (const [k, v] of Object.entries({ viewBox: "0 0 20 20", width: "18", height: "18", fill: "none", stroke: "currentColor", "stroke-width": "1.6", "stroke-linecap": "round", "stroke-linejoin": "round", "aria-hidden": "true" })) svg.setAttribute(k, v);
  svg.innerHTML = paths; // constant strings from this codebase only
  return svg;
}
export const problem = (e: unknown): string => (e instanceof Error ? e.message : String(e));
