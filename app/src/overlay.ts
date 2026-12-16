import { h, on } from "./bridge";
interface Mark { kind: "act" | "point"; x: number; y: number; w: number; h: number; label: string }

const cursor = h("div", { id: "cursor" });
cursor.innerHTML = '<svg viewBox="0 0 24 24"><path d="M3 2l17 8.2-7.3 2.1L9 19.5z" fill="#f2541b" stroke="#fff" stroke-width="1.6" stroke-linejoin="round"/></svg>';
const text = h("span");
const ring = h("div", { id: "ring" }, text);
document.getElementById("app")!.append(cursor, ring);
let hide = 0;

on<Mark>("mark", (m) => {
  clearTimeout(hide);
  const x = m.x + m.w / 2, y = m.y + m.h / 2;
  if (m.kind === "point") {
    Object.assign(ring.style, { transform: `translate(${m.x - 9}px, ${m.y - 9}px)`, width: `${m.w + 18}px`, height: `${m.h + 18}px` });
    ring.classList.toggle("up", m.y + m.h + 70 > innerHeight);
    text.textContent = m.label;
    ring.classList.add("on");
    cursor.classList.remove("on");
    hide = window.setTimeout(() => ring.classList.remove("on"), 8000);
    return;
  }
  ring.classList.remove("on");
  cursor.style.transform = `translate(${x - 3}px, ${y - 2}px)`;
  cursor.classList.add("on");
  const tap = h("div", { className: "tap" });
  Object.assign(tap.style, { left: `${x}px`, top: `${y}px` });
  tap.onanimationend = () => tap.remove();
  document.body.append(tap);
  hide = window.setTimeout(() => cursor.classList.remove("on"), 4000);
});
// Pointing outlives the task: "show me how" ends right after the ring appears.
on("clear", () => cursor.classList.remove("on"));
