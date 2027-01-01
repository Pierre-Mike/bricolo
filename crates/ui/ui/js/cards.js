// The cards layout, the default (docs/research/app-vs-widget.md): one card
// per app. Home shows the apps you use, each card holding the app's status,
// its widget, its main switch and the switches you pinned. Apps becomes a
// list for managing them. Setup and problems fold into one line each above
// the cards. `?layout=classic` brings back the old layout in the dev hub.

import { openApp, dot, stateText } from "./apps.js";
import { renderAsk } from "./ask.js";
import { controlSwitch } from "./controls.js";
import { emptyState, h } from "./dom.js";
import { chordLabel } from "./chord.js";
import { icon } from "./icons.js";
import { problemCount, problems, renderSetup, setupLeft, setupTotal } from "./home.js";
import { actions, apps, displayName, firstValue, health, mainSwitch, onHome, onItsCard, pinKey, prefs, view } from "./store.js";
import { hasFace, widgetBody } from "./widget.js";

// Which fold above the cards is open: "attention", "setup" or none.
let unfolded = null;

const stop = (e) => e.stopPropagation();

// A switch on a card that flips the switch, not open the card.
function cardSwitch(a, sw, where) {
  return h("span", { class: "stop", onclick: stop, onkeydown: stop }, controlSwitch(a.owner, sw, where));
}

function openOnKey(a) {
  return (e) => {
    if (e.target !== e.currentTarget || (e.key !== "Enter" && e.key !== " ")) return;
    e.preventDefault();
    openApp(a.key);
  };
}

// A widget with graphs needs room to read: two columns.
const wide = (a) => !hasFace(a.widget) && (a.widget?.gauges ?? []).some((g) => (g.history ?? []).length > 0);

function statusLine(a) {
  if (a.item.error && health(a) !== "ok") {
    return h("p", { class: `card-status ${health(a) === "warn" ? "warn-text" : "error-text"}`, title: a.item.error }, a.item.error.split(":")[0]);
  }
  if (a.item.state === "disabled") return h("p", { class: "card-status meta" }, "Off");
  // These say it better themselves.
  const w = a.widget;
  if (w?.route || w?.summary || w?.keys || w?.play_id) return null;
  if (a.tile?.status_text) return h("p", { class: "card-status" }, a.tile.status_text);
  return null;
}

function homeCard(a) {
  // The play button stands in for its switch.
  const main = a.widget?.play_id && mainSwitch(a)?.id === a.widget.play_id ? null : mainSwitch(a);
  const pinned = (a.tile?.switches ?? []).filter((sw) => !onItsCard(a, sw) && prefs.pins.has(pinKey(a.owner, sw.id)));
  const name = displayName(a);
  return h(
    "article",
    {
      class: `tile home-card${wide(a) ? " wide" : ""}${health(a) === "off" ? " dim" : ""}`,
      "data-card": a.key,
      "data-focus": `card:${a.key}`,
      tabindex: "0",
      "aria-label": `${name}, ${stateText(a)}`,
      "aria-haspopup": "dialog",
      onclick: () => openApp(a.key),
      onkeydown: openOnKey(a),
    },
    h(
      "div",
      { class: "tile-head" },
      h("h3", {}, dot(a), h("span", { class: "name" }, name)),
      main ? h("span", { class: "switch-label", title: main.label || main.id }, h("span", { class: "switch-text" }, main.label || main.id), cardSwitch(a, main, "home")) : null,
    ),
    statusLine(a),
    a.widget && a.item.state !== "disabled" ? widgetBody(a, "home") : null,
    pinned.length
      ? h(
          "div",
          { class: "card-switches" },
          pinned.map((sw) => h("div", { class: "card-switch" }, h("span", { class: "grow" }, sw.label || sw.id), cardSwitch(a, sw, "home"))),
        )
      : null,
  );
}

// One line that unfolds: the problems, or the setup walkthrough.
function fold(key, tone, iconName, text, body) {
  const open = unfolded === key;
  return [
    h(
      "button",
      {
        class: `fold ${tone}${open ? " open" : ""}`,
        "aria-expanded": String(open),
        "data-focus": `fold:${key}`,
        onclick: () => {
          unfolded = open ? null : key;
          actions.render();
        },
      },
      icon(iconName, { size: 15 }),
      h("span", { class: "grow" }, text),
      h("span", { class: "fold-chevron" }, icon("chevron", { size: 13 })),
    ),
    open ? h("div", { class: "fold-body" }, body()) : null,
  ];
}

function problemList(list) {
  return h(
    "div",
    { class: "problems" },
    list.map((p) =>
      h(
        "div",
        { class: `problem ${p.level}` },
        h("span", { class: "problem-icon" }, icon(p.level === "err" ? "error" : "alert", { size: 15 })),
        h("span", { class: "grow" }, h("b", {}, p.who), h("span", { class: "problem-what" }, p.what)),
        p.fix,
        h("button", { class: "btn ghost sm", onclick: p.open }, "Details", icon("chevron", { size: 12 })),
      ),
    ),
  );
}

export function renderHomeCards() {
  problemCount();
  const list = problems();
  const left = setupLeft();
  const all = apps();
  const cards = all.filter(onHome).sort((x, y) => displayName(x).localeCompare(displayName(y)));
  const elsewhere = all.length - cards.length;
  const n = list.length;
  return h(
    "div",
    { class: "home cards-home" },
    renderAsk(),
    h(
      "div",
      { class: "folds" },
      n
        ? fold("attention", list.some((p) => p.level === "err") ? "err" : "warn", "alert", `${n} thing${n === 1 ? "" : "s"} need${n === 1 ? "s" : ""} attention`, () => problemList(list))
        : null,
      left ? fold("setup", "info", "info", `Set up this Mac: ${left} of ${setupTotal()} grants left`, () => renderSetup()) : null,
    ),
    cards.length
      ? h("div", { class: "grid home-cards" }, cards.map(homeCard))
      : emptyState({
          icon: "apps",
          title: all.length ? "Nothing on Home yet" : "No apps yet",
          text: all.length ? "Open an app and turn on Show on Home." : "Ask for one above, or add one from a terminal.",
        }),
    elsewhere > 0 && cards.length
      ? h(
          "p",
          { class: "home-more meta" },
          `${elsewhere} more app${elsewhere === 1 ? "" : "s"} not on Home. `,
          h("button", { class: "linkish", onclick: () => actions.go("apps") }, "See all apps"),
        )
      : null,
  );
}

// Apps, as a list to manage them.

function moveInList(e) {
  const delta = { ArrowUp: -1, ArrowDown: 1 }[e.key];
  if (!delta) return;
  const rows = [...e.currentTarget.querySelectorAll(".app-row")];
  const at = rows.indexOf(document.activeElement);
  if (at < 0) return;
  e.preventDefault();
  rows[Math.min(rows.length - 1, Math.max(0, at + delta))].focus();
}

function appRow(a) {
  const name = displayName(a);
  const hotkeys = Object.values(a.item.hotkeys ?? {});
  // What the app says, else its widget's first value, else its state.
  const first = firstValue(a.widget);
  const what =
    a.item.error && health(a) !== "ok"
      ? h("span", { class: `row-what ${health(a) === "warn" ? "warn-text" : "error-text"}`, title: a.item.error }, a.item.error.split(":")[0])
      : a.item.state !== "disabled" && !a.tile?.status_text && first
        ? h("span", { class: "row-what meta" }, `${first.label} `, h("b", {}, first.value))
        : h("span", { class: "row-what meta" }, a.item.state === "disabled" ? "Off" : a.tile?.status_text || stateText(a));
  return h(
    "div",
    {
      class: `app-row${health(a) === "off" ? " dim" : ""}`,
      role: "listitem",
      "data-card": a.key,
      "data-focus": `card:${a.key}`,
      tabindex: "0",
      "aria-label": `${name}, ${stateText(a)}`,
      "aria-haspopup": "dialog",
      onclick: () => openApp(a.key),
      onkeydown: openOnKey(a),
    },
    dot(a),
    h("span", { class: "row-name" }, name),
    what,
    h(
      "span",
      { class: "row-tail" },
      hotkeys.slice(0, 2).map((chord) => h("kbd", {}, chordLabel(chord))),
      hotkeys.length > 2 ? h("span", { class: "meta" }, `+${hotkeys.length - 2}`) : null,
      onHome(a) ? h("span", { class: "badge on-home", title: "Has a card on Home" }, icon("home", { size: 11 }), "Home") : null,
      icon("chevron", { size: 13 }),
    ),
  );
}

export function renderAppsList() {
  const q = view.filter.toLowerCase();
  const list = apps()
    .filter((a) => !q || `${displayName(a)} ${a.item.name} ${a.tile?.status_text ?? ""}`.toLowerCase().includes(q))
    .sort((x, y) => displayName(x).localeCompare(displayName(y)));
  return h(
    "div",
    {},
    apps().length === 0
      ? null
      : h(
          "div",
          { class: "toolbar apps-toolbar", "data-header": "" },
          h("input", {
            type: "search",
            placeholder: "Filter apps",
            "aria-label": "Filter apps",
            value: view.filter,
            "data-focus": "apps-filter",
            oninput: (e) => {
              if (e.isComposing) return;
              view.filter = e.target.value;
              actions.render();
            },
            oncompositionend: (e) => {
              view.filter = e.target.value;
              actions.render();
            },
            onkeydown: (e) => {
              if (e.key === "Escape" && view.filter) {
                e.stopPropagation();
                view.filter = "";
                actions.render();
              }
            },
          }),
        ),
    list.length
      ? h("div", { class: "app-list", role: "list", onkeydown: moveInList }, list.map(appRow))
      : emptyState({
          icon: apps().length ? "search" : "apps",
          title: apps().length ? "Nothing matches" : "No apps yet",
          text: apps().length ? `No app's name or status mentions “${view.filter}”. Esc clears the filter.` : "Start one from a terminal with bricolo new-script <name>.",
        }),
  );
}
