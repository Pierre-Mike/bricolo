// What the hub knows and remembers, shared by its modules: the node's last
// report (`model`), where the user is (`view`), what they pinned (`prefs`,
// kept in localStorage) and the calls hub.js wires in (`actions`).

export const model = {
  connected: false,
  reason: "",
  status: null,
  statusAt: 0,
  ui: { tiles: {}, widgets: {}, panels: [] },
  logs: [],
  canStart: false,
};

export const view = {
  current: "home",
  // The app whose drawer is open, as "plugin:<name>" or "script:<name>".
  open: null,
  tab: "now",
  filter: "",
  kind: "all",
  // Per plugin: the last `settings` answer, unsaved edits and the last error.
  settings: {},
  drafts: {},
  settingsError: {},
  // Plugins whose Advanced settings are unfolded.
  advancedOpen: new Set(),
};

// Set by hub.js: send (errors go to the logs), quietly (errors come back),
// render, and toast.
export const actions = {};

const PREFS = "bricolo-hub-prefs";

function loadPrefs() {
  try {
    const saved = JSON.parse(localStorage.getItem(PREFS) ?? "{}");
    return {
      pins: new Set(saved.pins ?? []),
      hiddenWidgets: new Set(saved.hiddenWidgets ?? []),
      setupDone: saved.setupDone === true,
      // A layout counts only once someone picked it with ?layout=, so a
      // "classic" saved back when it was the default does not stick.
      layout: layoutFromUrl() ?? (saved.layoutPicked && saved.layout === "classic" ? "classic" : "cards"),
      layoutPicked: layoutFromUrl() !== null || saved.layoutPicked === true,
      homeAdded: new Set(saved.homeAdded ?? []),
      homeRemoved: new Set(saved.homeRemoved ?? []),
    };
  } catch {
    return { pins: new Set(), hiddenWidgets: new Set(), setupDone: false, layout: layoutFromUrl() ?? "cards", layoutPicked: layoutFromUrl() !== null, homeAdded: new Set(), homeRemoved: new Set() };
  }
}

// The layout: "cards" (the default: one card per app, see
// docs/research/app-vs-widget.md) or "classic" (Home with widgets and pins,
// Apps as cards). `?layout=classic` picks the old one in the dev hub, and the
// hub remembers it.
function layoutFromUrl() {
  const asked = new URLSearchParams(globalThis.location?.search ?? "").get("layout");
  return asked === "cards" || asked === "classic" ? asked : null;
}

// pins: "<owner>\u0000<switch id>"; hiddenWidgets: owners whose widget
// stays off Home; setupDone: the user closed Home's setup walkthrough.
// In the cards layout, homeAdded and homeRemoved are the owners the user
// put on Home or took off it, against the default (onHome below).
export const prefs = loadPrefs();
// A layout picked with ?layout= is kept for the next start.
if (layoutFromUrl()) savePrefs();

export function savePrefs() {
  localStorage.setItem(
    PREFS,
    JSON.stringify({
      pins: [...prefs.pins],
      hiddenWidgets: [...prefs.hiddenWidgets],
      setupDone: prefs.setupDone,
      layout: prefs.layout,
      layoutPicked: prefs.layoutPicked,
      homeAdded: [...prefs.homeAdded],
      homeRemoved: [...prefs.homeRemoved],
    }),
  );
}

export const pinKey = (owner, id) => `${owner}\u0000${id}`;

// Every plugin and script as one list of apps.
export function apps() {
  const s = model.status;
  if (!s) return [];
  const list = [
    ...(s.plugins ?? []).map((item) => ({ kind: "plugin", item, owner: item.name })),
    ...(s.scripts ?? []).map((item) => ({ kind: "script", item, owner: `${item.name}.lua` })),
  ];
  return list.map((a) => ({
    ...a,
    key: `${a.kind}:${a.item.name}`,
    label: a.kind === "script" ? `${a.item.name}.lua` : a.item.name,
    tile: a.item.state === "disabled" ? null : model.ui.tiles?.[a.owner] ?? null,
    widget: model.ui.widgets?.[a.owner] ?? null,
  }));
}

export const findApp = (key) => apps().find((a) => a.key === key);

// The switch that stands for the whole app: the one its widget's route
// names, else the only one its controls have.
export function mainSwitch(a) {
  const switches = a.tile?.switches ?? [];
  const id = a.widget?.route?.switch_id;
  return switches.find((sw) => sw.id === id) ?? (switches.length === 1 ? switches[0] : null);
}

// Whether the app's card always shows this switch: at its top, or in its
// widget as the play button or under the keys.
export const onItsCard = (a, sw) => sw === mainSwitch(a) || sw.id === a.widget?.keys?.switch_id || sw.id === a.widget?.play_id;

// The first value of a widget, {label, value}, for a line about the app.
export function firstValue(w) {
  const split = w?.split && { label: w.split.note, value: w.split.value };
  return w?.gauges?.[0] ?? split ?? w?.day?.tracks?.[0] ?? w?.rows?.[0] ?? null;
}

// "ok", "warn", "err" or "off", for the dot next to an app's name.
export function health(a) {
  const state = a.item.state;
  if (state === "disabled" || state === "stopped") return "off";
  if (state !== "running") return "err";
  return a.item.error ? "warn" : "ok";
}

// The class of that dot. While the app itself runs well, its widget's route
// colors it: green next to a tunnel that is down says the wrong thing.
const ROUTE_DOT = { ok: "ok", warn: "warn", error: "err", idle: "off" };
export function dotTone(a) {
  const route = a.widget?.route;
  return health(a) === "ok" && route ? ROUTE_DOT[route.tone] ?? "off" : health(a);
}

export const cardsLayout = () => prefs.layout === "cards";

// In the cards layout, whether an app has a card on Home. By default an
// app with something to see or flip there does: values, or a switch.
export function onHome(a) {
  if (prefs.homeRemoved.has(a.owner)) return false;
  if (prefs.homeAdded.has(a.owner)) return true;
  return !!a.widget || (a.tile?.switches.length ?? 0) > 0;
}

export function setOnHome(a, on) {
  prefs.homeAdded.delete(a.owner);
  prefs.homeRemoved.delete(a.owner);
  const byDefault = !!a.widget || (a.tile?.switches.length ?? 0) > 0;
  if (on !== byDefault) (on ? prefs.homeAdded : prefs.homeRemoved).add(a.owner);
  savePrefs();
}

// One name per app in the cards layout: "voice-agent" reads "Voice agent",
// "center_window.lua" reads "Center window".
export function displayName(a) {
  const base = a.item.name.replace(/[-_]+/g, " ").trim();
  return base.charAt(0).toUpperCase() + base.slice(1);
}
