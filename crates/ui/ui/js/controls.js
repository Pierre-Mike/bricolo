// An app's controls, the same everywhere they show: its card, its drawer,
// Home's pins and the palette. A switch shows the state the user asked for
// until the node's `ui` event agrees, or snaps back after a few seconds or
// on an error. A button ignores clicks while its request runs. Requests go
// one at a time, so a quick on, off reaches the app in that order.

import { h, toggle } from "./dom.js";
import { actions } from "./store.js";

const PENDING_MS = 4000;
const COOLDOWN_MS = 400;
const DONE_MS = 1200;

const keyOf = (owner, id) => `${owner}\u0000${id}`;

// Switches flipped but not yet seen in `model.ui`: key -> the asked state.
const pending = new Map();
const timers = new Map();
// Buttons: key -> "busy" while the request runs, then "done" for a moment.
const buttons = new Map();

let chain = Promise.resolve();
const inOrder = (run) => (chain = chain.then(run, run));

// What a switch should show now.
function shown(owner, sw) {
  const k = keyOf(owner, sw.id);
  if (!pending.has(k)) return { on: sw.on, busy: false };
  const asked = pending.get(k);
  if (sw.on === asked) {
    pending.delete(k);
    clearTimeout(timers.get(k));
    return { on: sw.on, busy: false };
  }
  return { on: asked, busy: true };
}

export async function sendSwitch(owner, id, on) {
  const k = keyOf(owner, id);
  pending.set(k, on);
  clearTimeout(timers.get(k));
  timers.set(
    k,
    setTimeout(() => {
      if (pending.delete(k)) actions.render();
    }, PENDING_MS),
  );
  actions.render();
  const answer = await inOrder(() => actions.send({ cmd: "ui-action", action: { kind: "switch", owner, id, on } }));
  if (!answer || answer.error) {
    pending.delete(k);
    actions.render();
  }
}

export const sendButton = (owner, id) =>
  inOrder(() => actions.send({ cmd: "ui-action", action: { kind: "button", owner, id } }));

// One of an app's switches. `label` names it for screen readers; `where`
// keeps the keyboard on it across re-renders when the same switch shows
// twice (card and Home).
export function controlSwitch(owner, sw, where = "") {
  const state = shown(owner, sw);
  return toggle(state.on, (on) => sendSwitch(owner, sw.id, on), sw.label || sw.id, {
    focus: `sw:${where}:${owner}:${sw.id}`,
    busy: state.busy,
  });
}

// A button that runs `run` (a promise) once per click. Props pass through;
// `key` names it for the busy state and for focus.
export function busyButton(key, props, ...children) {
  const state = buttons.get(key);
  return h(
    "button",
    {
      ...props,
      class: `${props.class ?? "btn"}${state ? ` ${state}` : ""}`,
      "data-focus": `btn:${key}`,
      "aria-busy": state === "busy" ? "true" : null,
      onclick: async (e) => {
        if (buttons.get(key) === "busy") return;
        buttons.set(key, "busy");
        actions.render();
        let answer;
        try {
          answer = await props.run(e);
        } finally {
          await new Promise((r) => setTimeout(r, COOLDOWN_MS));
          const ok = answer !== undefined && !answer?.error;
          if (ok) {
            buttons.set(key, "done");
            setTimeout(() => {
              if (buttons.get(key) === "done") {
                buttons.delete(key);
                actions.render();
              }
            }, DONE_MS);
          } else {
            buttons.delete(key);
          }
          actions.render();
        }
      },
      run: null,
    },
    ...children,
  );
}

// One of an app's buttons.
export function controlButton(owner, b) {
  return busyButton(`ctl:${owner}:${b.id}`, { class: "btn", title: b.label || b.id, run: () => sendButton(owner, b.id) }, h("span", { class: "btn-text" }, b.label || b.id));
}

// Tiles and widgets as they were last drawn, to skip a redraw for a `ui`
// event that only moved panels (a live caption updates many times a second).
let lastShown = "";
export function tilesChanged(ui) {
  const now = JSON.stringify([ui?.tiles ?? {}, ui?.widgets ?? {}]);
  if (now === lastShown) return false;
  lastShown = now;
  return true;
}
