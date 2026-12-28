// An app's controls, the same everywhere they show: its card, its drawer,
// Home's pins and the palette. A switch shows the state the user asked for
// until the node's `ui` event agrees, or snaps back after a few seconds or
// on an error. A button ignores clicks while its request runs. Requests go
// one at a time, so a quick on, off reaches the app in that order. A slider
// sends while it is dragged, skipping the values a slow app has no time for.

import { h, toggle } from "./dom.js";
import { icon } from "./icons.js";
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

// Sliders. key -> what the user asked for and `model.ui` may not show yet,
// and what is still to be sent: {value, muted}, either left out.
const asked = new Map();
const unsent = new Map();
const sending = new Set();

function shownSlider(owner, s) {
  const k = keyOf(owner, s.id);
  const want = asked.get(k);
  if (!want) return s;
  if (!sending.has(k) && Object.entries(want).every(([key, v]) => s[key] === v)) {
    asked.delete(k);
    clearTimeout(timers.get(`slider:${k}`));
    return s;
  }
  return { ...s, ...want };
}

async function sendSlider(owner, id, change) {
  const k = keyOf(owner, id);
  asked.set(k, { ...asked.get(k), ...change });
  unsent.set(k, { ...unsent.get(k), ...change });
  clearTimeout(timers.get(`slider:${k}`));
  timers.set(
    `slider:${k}`,
    setTimeout(() => {
      if (asked.delete(k)) actions.render();
    }, PENDING_MS),
  );
  if (sending.has(k)) return;
  sending.add(k);
  while (unsent.has(k)) {
    const next = unsent.get(k);
    unsent.delete(k);
    const answer = await inOrder(() => actions.send({ cmd: "ui-action", action: { kind: "slider", owner, id, ...next } }));
    if (!answer || answer.error) {
      unsent.delete(k);
      asked.delete(k);
    }
  }
  sending.delete(k);
  actions.render();
}

// A redraw replaces the elements, which would end a drag, so while a slider
// is held it waits until the slider is let go.
let held = false;
let missedRedraw = false;

export function redrawMustWait() {
  if (held) missedRedraw = true;
  return held;
}

function hold(slider) {
  if (held) return;
  held = true;
  // Let go outside the slider, the browser clicks what holds both places:
  // the card, which would open the app.
  const swallow = (e) => {
    if (e.target !== slider) e.stopPropagation();
  };
  const release = () => {
    for (const name of ["pointerup", "pointercancel"]) window.removeEventListener(name, release, true);
    window.removeEventListener("blur", release);
    // After the click and the slider's last input event.
    setTimeout(() => {
      window.removeEventListener("click", swallow, true);
      held = false;
      if (missedRedraw) {
        missedRedraw = false;
        actions.render();
      }
    }, 0);
  };
  window.addEventListener("click", swallow, true);
  for (const name of ["pointerup", "pointercancel"]) window.addEventListener(name, release, true);
  window.addEventListener("blur", release);
}

// A switch drawn as a round play and stop button, for a widget's `play_id`.
export function playButton(owner, sw, where = "") {
  const state = shown(owner, sw);
  const name = sw.label || sw.id;
  return h(
    "button",
    {
      class: `play-button${state.on ? " on" : ""}`,
      title: state.on ? "Stop" : name,
      "aria-label": name,
      "aria-pressed": String(state.on),
      "aria-busy": state.busy ? "true" : null,
      "data-focus": `play:${where}:${owner}:${sw.id}`,
      onclick: (e) => {
        e.stopPropagation();
        sendSwitch(owner, sw.id, !state.on);
      },
      // The card around it opens the app on Enter or Space.
      onkeydown: (e) => (e.key === "Enter" || e.key === " ") && e.stopPropagation(),
    },
    icon(state.on ? "stop" : "play", { size: 20 }),
  );
}

// One of a widget's sliders: mute, name, slider and value on one line, or
// with `stacked` the name and value above the slider. `where` as in
// controlSwitch.
export function controlSlider(owner, slider, where = "", { stacked = false } = {}) {
  const s = shownSlider(owner, slider);
  const name = s.label || s.id;
  // A muted slider keeps its value in sight: it is what unmuting goes back to.
  const text = (value) => (s.muted ? `muted, ${value}%` : `${value}%`);
  const out = h("b", {}, `${s.value}%`);
  const input = h("input", {
    type: "range",
    min: "0",
    max: "100",
    value: s.value,
    "aria-label": name,
    "aria-valuetext": text(s.value),
    "data-focus": `sl:${where}:${owner}:${s.id}`,
    onpointerdown: () => hold(input),
    oninput: () => {
      const value = Number(input.value);
      out.textContent = `${value}%`;
      input.setAttribute("aria-valuetext", text(value));
      sendSlider(owner, s.id, { value });
    },
  });
  const stop = (e) => e.stopPropagation();
  const mute =
    s.muted == null
      ? null
      : h(
          "button",
          {
            class: s.muted ? "slider-mute on" : "slider-mute",
            title: s.muted ? "Unmute" : "Mute",
            "aria-label": `Mute ${name}`,
            "aria-pressed": String(s.muted),
            "data-focus": `slm:${where}:${owner}:${s.id}`,
            onclick: () => {
              sendSlider(owner, s.id, { muted: !s.muted });
              actions.render();
            },
          },
          icon(s.muted ? "muted" : "sound", { size: 15 }),
        );
  // The card around it opens the app on a click or Enter.
  return h(
    "div",
    { class: s.muted ? "widget-slider muted" : "widget-slider", onclick: stop, onkeydown: (e) => e.key !== "Escape" && !e.metaKey && !e.ctrlKey && stop(e) },
    stacked ? h("div", { class: "gauge-top" }, h("span", {}, name), out) : null,
    stacked ? h("div", { class: "slider-line" }, mute, input) : h("div", { class: "slider-line" }, mute, h("span", { class: "slider-name", title: name }, name), input, out),
    s.note ? h("p", { class: "gauge-note" }, s.note) : null,
  );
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
