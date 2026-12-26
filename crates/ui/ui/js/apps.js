// The Apps view and an app's drawer. Plugins and scripts are one list; a
// card shows the name, state, one line and the main switch, and a click
// opens the drawer with the tabs Now, Controls, Settings, Shortcuts and
// Health.

import { chordLabel, hotkeyChip, hotkeyErrors, shortcutName } from "./chord.js";
import { badge, commands, emptyState, h, toggle } from "./dom.js";
import { icon } from "./icons.js";
import { actions, apps, cardsLayout, displayName, dotTone, findApp, health, mainSwitch, model, onHome, pinKey, prefs, savePrefs, setOnHome, view } from "./store.js";
import { busyButton, controlButton, controlSwitch } from "./controls.js";
import { widgetBody } from "./widget.js";

// A switch that does not open the card it sits on, by click or by key.
function switchFor(a, sw, where) {
  const stop = (e) => e.stopPropagation();
  return h("span", { class: "stop", onclick: stop, onkeydown: stop }, controlSwitch(a.owner, sw, where));
}

// How an app's state reads, in words, wherever it shows.
export function stateText(a) {
  const state = a.item.state;
  if (state === "disabled") return "Off";
  if (state === "stopped") return "Stopped";
  if (health(a) === "err") return "Failed";
  return a.item.error ? "Running, with a warning" : "Running";
}

export function dot(a) {
  const note = health(a) === "ok" ? a.widget?.route?.note : null;
  return h("span", { class: `dot ${dotTone(a)}`, role: "img", "aria-label": note || stateText(a) });
}

// Turn on or off, and Reload, for the drawer's head and Health.
function enableRequest(a) {
  return { cmd: a.item.state !== "disabled" ? "disable" : "enable", [a.kind]: a.item.name };
}

function reloadRequest(a) {
  return a.kind === "plugin" ? { cmd: "reload", plugin: a.item.name } : { cmd: "reload-script", script: a.item.name };
}

// One line under the name: what the app says, else its error, else its
// widget's first gauge or row.
function glance(a) {
  // The card keeps the error short ("init failed"); the drawer has all of it.
  if (a.item.error && health(a) !== "ok") {
    const tone = health(a) === "warn" ? "warn-text" : "error-text";
    return h("p", { class: `glance ${tone}`, title: a.item.error }, a.item.error.split(":")[0]);
  }
  if (a.tile?.status_text) return h("p", { class: "glance" }, a.tile.status_text);
  const row = a.widget?.gauges?.[0] ?? a.widget?.rows?.[0];
  if (row) return h("p", { class: "glance" }, h("span", { class: "meta" }, `${row.label} `), h("b", {}, row.value));
  if (a.item.state !== "running") return h("p", { class: "glance meta" }, stateText(a));
  return null;
}

function appCard(a) {
  const main = mainSwitch(a);
  const hotkeys = Object.values(a.item.hotkeys ?? {});
  const controls = (a.tile?.switches.length ?? 0) + (a.tile?.buttons.length ?? 0);
  const unsaved = Object.keys(view.drafts[a.item.name] ?? {}).length;
  return h(
    "article",
    {
      class: `tile app-card ${health(a) === "off" ? "dim" : ""}`,
      "data-card": a.key,
      // Re-renders give the keyboard back to this card (hub.js keepingFocus).
      "data-focus": `card:${a.key}`,
      tabindex: "0",
      "aria-label": `${a.label}, ${stateText(a)}`,
      "aria-haspopup": "dialog",
      onclick: () => openApp(a.key),
      onkeydown: (e) => {
        if (e.target !== e.currentTarget || (e.key !== "Enter" && e.key !== " ")) return;
        e.preventDefault();
        openApp(a.key);
      },
    },
    h(
      "div",
      { class: "tile-head" },
      h(
        "h3",
        { title: a.item.version ? `${a.label} v${a.item.version}` : a.label },
        dot(a),
        h("span", { class: "name" }, a.label),
        a.kind === "script" ? h("span", { class: "kind-icon", title: "Lua script" }, icon("script", { size: 13 })) : null,
      ),
      main ? h("span", { class: "switch-label", title: main.label || main.id }, h("span", { class: "switch-text" }, main.label || main.id), switchFor(a, main, "card")) : null,
    ),
    glance(a) ?? h("p", { class: "glance meta" }, "Running"),
    hotkeys.length || controls > (main ? 1 : 0) || unsaved
      ? h(
          "div",
          { class: "card-foot" },
          unsaved ? h("span", { class: "unsaved", title: "Settings changed but not saved" }, `${unsaved} unsaved`) : null,
          hotkeys.slice(0, 3).map((chord) => h("kbd", {}, chordLabel(chord))),
          hotkeys.length > 3 ? h("span", { class: "meta" }, `+${hotkeys.length - 3}`) : null,
          controls > (main ? 1 : 0)
            ? h("span", { class: "meta controls-count", title: `${controls} controls` }, icon("toggle", { size: 12 }), String(controls))
            : null,
        )
      : null,
  );
}

export function renderApps() {
  const q = view.filter.toLowerCase();
  const list = apps()
    .filter((a) => view.kind === "all" || a.kind === view.kind)
    .filter((a) => !q || `${a.label} ${a.tile?.status_text ?? ""} ${a.tile?.title ?? ""}`.toLowerCase().includes(q))
    .sort((x, y) => x.label.localeCompare(y.label));
  const seg = (kind, label) =>
    h(
      "button",
      {
        class: view.kind === kind ? "on" : "",
        "aria-pressed": String(view.kind === kind),
        "data-focus": `seg:${kind}`,
        onclick: () => {
          view.kind = kind;
          actions.render();
        },
      },
      label,
    );
  return h(
    "div",
    {},
    // Nothing to filter until the node runs an app.
    apps().length === 0 ? null : h(
      "div",
      { class: "toolbar apps-toolbar", "data-header": "" },
      h("input", {
        type: "search",
        placeholder: "Filter apps",
        "aria-label": "Filter apps",
        value: view.filter,
        "data-focus": "apps-filter",
        oninput: (e) => {
          // Mid-accent (option+e on macOS) the field must not be replaced.
          if (e.isComposing) return;
          view.filter = e.target.value;
          actions.render();
        },
        oncompositionend: (e) => {
          view.filter = e.target.value;
          actions.render();
        },
        onkeydown: (e) => {
          // Esc empties the filter first; only an empty one lets Esc hide the hub.
          if (e.key === "Escape" && view.filter) {
            e.stopPropagation();
            view.filter = "";
            actions.render();
          }
        },
      }),
      h("div", { class: "seg", role: "group", "aria-label": "Show" }, seg("all", "All"), seg("plugin", "Plugins"), seg("script", "Scripts")),
    ),
    list.length
      ? h("div", { class: "app-grid", onkeydown: moveInGrid }, list.map(appCard))
      : apps().length
        ? emptyState({
            icon: "search",
            title: view.filter ? "Nothing matches" : `No ${view.kind}s`,
            text: view.filter
              ? `No ${view.kind === "all" ? "app" : view.kind}'s name or status mentions “${view.filter}”. Esc clears the filter.`
              : `This node runs no ${view.kind}s.`,
          })
        : emptyState({
            icon: "apps",
            title: "No apps yet",
            text: "Start one from a terminal:",
            action: commands([
              ["bricolo new-script <name>", "a Lua script"],
              ["bricolo new <name>", "a plugin in Rust"],
              ["bricolo install <folder>", "install one"],
            ]),
          }),
  );
}

// The drawer

// On, but not running: it failed to start or stopped on an error.
function failedApp(a) {
  return a.item.state !== "disabled" && health(a) === "err";
}

const FAILED_TEXT = "Not running: it failed to start. Health says why.";

export function openApp(key, tab) {
  const a = findApp(key);
  if (!a) return;
  view.open = key;
  // A failed app opens on Health, which says why and offers Reload.
  view.tab = tab ?? (failedApp(a) ? "health" : a.tile?.status_text || a.widget ? "now" : a.tile ? "controls" : a.kind === "plugin" ? "settings" : "shortcuts");
  // The cards layout has one Overview tab where the other has Now and Controls.
  if (cardsLayout()) view.tab = tab === "now" || tab === "controls" || !tab ? (failedApp(a) ? "health" : "overview") : tab;
  // Settings load with the drawer, so the tab counts are there from the
  // start and the tabs never shift.
  if (a.kind === "plugin") loadSettings(a);
  actions.render();
}

export function closeApp() {
  const key = view.open;
  view.open = null;
  actions.render();
  // Give the keyboard back to the card the drawer came from.
  if (key) document.querySelector(`[data-card="${CSS.escape(key)}"]`)?.focus();
}

// Arrow keys move between cards, row by row, the way Finder's icon view does.
function moveInGrid(e) {
  const step = { ArrowLeft: -1, ArrowRight: 1 }[e.key];
  const grid = e.currentTarget;
  const cards = [...grid.querySelectorAll(".app-card")];
  const at = cards.indexOf(document.activeElement);
  if (at < 0) return;
  const columns = getComputedStyle(grid).gridTemplateColumns.split(" ").length;
  const delta = step ?? { ArrowUp: -columns, ArrowDown: columns }[e.key];
  if (!delta) return;
  e.preventDefault();
  cards[Math.min(cards.length - 1, Math.max(0, at + delta))].focus();
}

// Tab keys: ← and → move along the drawer's tabs, Home and End to the ends.
function moveTab(e, a) {
  const keys = tabs().map(([key]) => key);
  const at = keys.indexOf(view.tab);
  const to = { ArrowLeft: at - 1, ArrowRight: at + 1, Home: 0, End: keys.length - 1 }[e.key];
  if (to === undefined) return;
  e.preventDefault();
  const next = keys[(to + keys.length) % keys.length];
  view.tab = next;
  if (next === "settings") loadSettings(a);
  actions.render();
  document.querySelector(".drawer .tabs button.on")?.focus();
}

const TABS = [
  ["now", "Now"],
  ["controls", "Controls"],
  ["settings", "Settings"],
  ["shortcuts", "Shortcuts"],
  ["health", "Health"],
];

const CARD_TABS = [
  ["overview", "Overview"],
  ["settings", "Settings"],
  ["shortcuts", "Shortcuts"],
  ["health", "Health"],
];

const tabs = () => (cardsLayout() ? CARD_TABS : TABS);

export function renderDrawer() {
  const root = document.getElementById("drawer-root");
  const a = view.open ? findApp(view.open) : null;
  // While the drawer is open, the hub behind it takes no clicks or keys.
  for (const behind of document.querySelectorAll("body > .sidebar, body > main")) behind.inert = !!a;
  if (!a) {
    view.open = null;
    root.replaceChildren();
    delete root.dataset.open;
    delete root.dataset.tab;
    return;
  }
  const main = mainSwitch(a);
  const settings = view.settings[a.item.name];
  const drafts = Object.keys(view.drafts[a.item.name] ?? {}).length;
  const counts = {
    overview: null,
    controls: (a.tile?.switches.length ?? 0) + (a.tile?.buttons.length ?? 0) || null,
    settings: drafts ? "•" : settings?.settings?.filter((s) => !s.hidden).length || null,
    shortcuts: Object.keys(a.item.hotkeys ?? {}).length || null,
    health: health(a) === "err" ? "!" : health(a) === "warn" ? "!w" : null,
  };
  const countLabel = (key, n) =>
    n === "!" ? "needs attention" : n === "!w" ? "has a warning" : n === "•" ? `${drafts} unsaved` : `${n} ${key === "settings" ? "settings" : key}`;
  // Only a drawer that just opened slides in; re-renders keep it still.
  const opening = root.dataset.open !== a.key;
  const sameTab = !opening && root.dataset.tab === view.tab;
  // A re-render keeps where the user had scrolled, in the tab and in its log.
  const scroll = sameTab ? root.querySelector(".drawer-body")?.scrollTop ?? 0 : 0;
  const oldTail = sameTab ? root.querySelector("[data-tail]") : null;
  const tailAtEnd = !oldTail || oldTail.scrollTop + oldTail.clientHeight >= oldTail.scrollHeight - 4;
  const tailScroll = oldTail?.scrollTop ?? 0;
  root.dataset.open = a.key;
  root.dataset.tab = view.tab;
  const enabled = a.item.state !== "disabled";
  if (!tabs().some(([key]) => key === view.tab)) view.tab = cardsLayout() ? "overview" : "now";
  const body = { overview: tabOverview, now: tabNow, controls: tabControls, settings: tabSettings, shortcuts: tabShortcuts, health: tabHealth }[view.tab](a);
  root.replaceChildren(
    h("div", { class: opening ? "scrim opening" : "scrim", onclick: closeApp }),
    h(
      "aside",
      { class: opening ? "drawer opening" : "drawer", role: "dialog", "aria-modal": "true", "aria-label": a.label },
      h(
        "div",
        { class: "drawer-head" },
        h(
          "div",
          { class: "tile-head" },
          h(
            "h2",
            {},
            dot(a),
            h("span", { class: "name" }, cardsLayout() ? displayName(a) : a.label),
            a.item.version ? h("span", { class: "version" }, `v${a.item.version}`) : null,
            cardsLayout() ? null : h("span", { class: "badge kind" }, icon(a.kind, { size: 11 }), a.kind),
          ),
          h(
            "div",
            { class: "row" },
            main ? h("span", { class: "meta switch-text", title: main.label || main.id }, main.label || main.id) : null,
            main ? switchFor(a, main, "head") : null,
            // The app's own on/off, apart from any switch it shows.
            busyButton(
              `power:${a.key}`,
              {
                class: `btn ghost icon-only power ${enabled ? "" : "is-off"}`,
                title: enabled ? `Turn ${a.label} off` : `Turn ${a.label} on`,
                "aria-label": enabled ? `Turn ${a.label} off` : `Turn ${a.label} on`,
                run: () => actions.send(enableRequest(a)),
              },
              icon("power"),
            ),
            h("button", { class: "btn ghost icon-only", title: "Close (Esc)", "aria-label": "Close", "data-focus": "drawer-close", onclick: closeApp }, icon("x")),
          ),
        ),
        h(
          "nav",
          { class: "tabs", role: "tablist", onkeydown: (e) => moveTab(e, a) },
          tabs().map(([key, label]) =>
            h(
              "button",
              {
                class: view.tab === key ? "on" : "",
                role: "tab",
                id: `drawer-tab-${key}`,
                "aria-controls": "drawer-panel",
                "aria-selected": String(view.tab === key),
                "data-focus": view.tab === key ? "drawer-tab" : null,
                tabindex: view.tab === key ? "0" : "-1",
                onclick: () => {
                  view.tab = key;
                  if (key === "settings") loadSettings(a);
                  actions.render();
                  document.querySelector(".drawer .tabs button.on")?.focus({ preventScroll: true });
                },
              },
              label,
              counts[key] != null
                ? h(
                    "span",
                    {
                      class: `n ${counts[key] === "!" ? "bad" : counts[key] === "!w" ? "warn" : counts[key] === "•" ? "draft" : ""}`,
                      "aria-label": countLabel(key, counts[key]),
                    },
                    counts[key] === "!w" ? "!" : counts[key],
                  )
                : null,
            ),
          ),
        ),
      ),
      h("div", { class: "drawer-body", role: "tabpanel", id: "drawer-panel", "aria-labelledby": `drawer-tab-${view.tab}` }, body),
      settingsFooter(a),
    ),
  );
  root.querySelector(".drawer-body").scrollTop = scroll;
  for (const box of root.querySelectorAll("[data-tail]")) {
    // The log follows new lines only while the user reads its end.
    box.scrollTop = tailAtEnd ? box.scrollHeight : tailScroll;
    box.classList.toggle("clipped", box.scrollHeight > box.clientHeight);
  }
  // A drawer that just opened takes the keyboard, on its current tab.
  if (opening) document.querySelector(".drawer .tabs button.on")?.focus({ preventScroll: true });
}

function nothing(text, name = "inbox") {
  return emptyState({ icon: name, text, small: true });
}

function widgetCard(a) {
  const w = a.widget;
  return h(
    "div",
    { class: "tile widget" },
    h("div", { class: "tile-head" }, h("h3", {}, w.title || a.label)),
    widgetBody(w, a.owner, "drawer"),
  );
}

const OFF_TEXT = "Turned off. The power button above turns it on.";

function tabNow(a) {
  if (failedApp(a)) return [nothing(FAILED_TEXT)];
  if (a.item.state === "disabled") return [nothing(OFF_TEXT, "power")];
  const shown = !prefs.hiddenWidgets.has(a.owner);
  return [
    a.tile?.status_text
      ? h("div", { class: "tile" }, h("div", { class: "meta" }, a.tile.title || "Status"), h("div", { class: "status-big" }, a.tile.status_text))
      : null,
    a.widget ? widgetCard(a) : null,
    a.widget
      ? h(
          "div",
          { class: "row between" },
          h("span", {}, "Show this widget on Home"),
          toggle(
            shown,
            (on) => {
              if (on) prefs.hiddenWidgets.delete(a.owner);
              else prefs.hiddenWidgets.add(a.owner);
              savePrefs();
              actions.render();
            },
            "Show this widget on Home",
            { focus: `widget-home:${a.owner}` },
          ),
        )
      : null,
    !a.tile?.status_text && !a.widget ? nothing("This app shows no status line and no widget.") : null,
  ];
}

// The cards layout's first tab: what the app says and shows, then what it
// can do, then whether it has a card on Home.
function tabOverview(a) {
  if (failedApp(a)) return [nothing(FAILED_TEXT)];
  if (a.item.state === "disabled") return [nothing(OFF_TEXT, "power")];
  const tile = a.tile;
  const main = mainSwitch(a);
  const home = onHome(a);
  return [
    h(
      "div",
      { class: "tile ov-home" },
      h(
        "div",
        { class: "row between" },
        h("span", {}, h("b", {}, "Show on Home"), h("span", { class: "meta" }, home ? " · its card shows the values and switch below" : " · a card with its status and switch")),
        toggle(
          home,
          (on) => {
            setOnHome(a, on);
            actions.render();
          },
          "Show on Home",
          { focus: `on-home:${a.owner}` },
        ),
      ),
    ),
    tile?.status_text || a.widget
      ? h(
          "div",
          { class: "tile" },
          tile?.status_text ? h("div", { class: "status-big" }, tile.status_text) : null,
          a.widget ? widgetBody(a.widget, a.owner, "drawer") : null,
        )
      : null,
    tile?.switches.length
      ? h(
          "div",
          { class: "tile" },
          h("div", { class: "meta" }, "Switches"),
          tile.switches.map((sw) => {
            const key = pinKey(a.owner, sw.id);
            const isMain = sw === main;
            const pinned = isMain || prefs.pins.has(key);
            const name = sw.label || sw.id;
            return h(
              "div",
              { class: "ctl-row" },
              h("span", { class: "grow ctl-label", title: name }, name),
              isMain
                ? h("span", { class: "meta", title: "An app's only switch is always on its card" }, "On its card")
                : h(
                    "button",
                    {
                      class: `pin ${pinned ? "on" : ""}`,
                      title: pinned ? "Take off its Home card" : "Show on its Home card",
                      "aria-pressed": String(pinned),
                      "data-focus": `pin:${key}`,
                      disabled: !home,
                      onclick: () => {
                        if (pinned) prefs.pins.delete(key);
                        else prefs.pins.add(key);
                        savePrefs();
                        actions.render();
                      },
                    },
                    pinned ? "On its card" : "Add to card",
                  ),
              switchFor(a, sw, "drawer"),
            );
          }),
        )
      : null,
    tile?.buttons.length
      ? h(
          "div",
          { class: "tile" },
          h("div", { class: "meta" }, "Actions"),
          h("div", { class: "buttons ctl-buttons" }, tile.buttons.map((b) => controlButton(a.owner, b))),
        )
      : null,
    !tile?.status_text && !a.widget && !tile?.switches.length && !tile?.buttons.length
      ? nothing(Object.keys(a.item.hotkeys ?? {}).length ? "This app shows nothing here. Its shortcuts run it." : "This app shows nothing here.")
      : null,
  ];
}

function tabControls(a) {
  const tile = a.tile;
  if (failedApp(a)) return [nothing(FAILED_TEXT)];
  if (!tile || (!tile.switches.length && !tile.buttons.length)) {
    const hasShortcuts = Object.keys(a.item.hotkeys ?? {}).length > 0;
    const text = a.item.state === "disabled" ? OFF_TEXT : hasShortcuts ? "This app has no controls. Its shortcuts run it." : "This app has no controls.";
    return [nothing(text)];
  }
  return [
    // The app's own heading for its controls, when it gives one.
    tile.title ? h("h3", { class: "ctl-title" }, tile.title) : null,
    tile.switches.length
      ? h(
          "div",
          { class: "tile" },
          tile.switches.map((sw) => {
            const key = pinKey(a.owner, sw.id);
            const pinned = prefs.pins.has(key);
            const name = sw.label || sw.id;
            return h(
              "div",
              { class: "ctl-row" },
              h("span", { class: "grow ctl-label", title: name }, name),
              h(
                "button",
                {
                  class: `pin ${pinned ? "on" : ""}`,
                  title: pinned ? "Unpin from Home" : "Pin to Home",
                  "aria-label": pinned ? `Unpin ${name} from Home` : `Pin ${name} to Home`,
                  "aria-pressed": String(pinned),
                  "data-focus": `pin:${key}`,
                  onclick: () => {
                    if (pinned) prefs.pins.delete(key);
                    else prefs.pins.add(key);
                    savePrefs();
                    actions.render();
                  },
                },
                pinned ? "Pinned" : "Pin",
              ),
              switchFor(a, sw, "drawer"),
            );
          }),
        )
      : null,
    tile.buttons.length
      ? h(
          "div",
          { class: "tile" },
          h("div", { class: "meta" }, "Actions"),
          h("div", { class: "buttons ctl-buttons" }, tile.buttons.map((b) => controlButton(a.owner, b))),
        )
      : null,
  ];
}

function tabShortcuts(a) {
  const hotkeys = Object.entries(a.item.hotkeys ?? {});
  if (!hotkeys.length) return [nothing("This app binds no shortcuts.")];
  const asked = a.item.hotkey_defaults ?? {};
  return [
    h("p", { class: "meta" }, "Click a shortcut, then press the new keys. Once you change one, a reset arrow puts back the app's own."),
    h(
      "div",
      { class: "tile" },
      hotkeys.map(([id, chord]) =>
        h(
          "div",
          { class: "ctl-row" },
          h("span", { class: "shortcut-id", title: `Hotkey id: ${id}` }, shortcutName(id)),
          h("span", { class: "grow" }, hotkeyChip({ kind: a.kind, name: a.item.name, id, chord, asked: asked[id], send: actions.quietly })),
          a.kind === "plugin"
            ? busyButton(
                `fire:${a.key}:${id}`,
                {
                  class: "btn sm",
                  title: "Deliver this hotkey now, as if pressed",
                  "aria-label": `Run ${shortcutName(id)}`,
                  run: () => actions.send({ cmd: "fire", plugin: a.item.name, hotkey: id }),
                },
                "Run",
              )
            : null,
        ),
      ),
    ),
    hotkeyErrors(a.kind, a.item.name).map((m) => h("p", { class: "error" }, m)),
  ];
}

function tabHealth(a) {
  const item = a.item;
  const enabled = item.state !== "disabled";
  // On, but not running: it failed to start, so Reload is the way out.
  const failed = enabled && health(a) === "err";
  const lines = model.logs.filter((l) => l.plugin === a.owner).slice(-15);
  return [
    // A running app with an error is a warning, amber like its dot.
    item.error ? h("p", { class: health(a) === "warn" ? "error warn" : "error", role: "alert" }, item.error) : null,
    h(
      "dl",
      { class: "kv tile" },
      h("dt", {}, "State"),
      h("dd", {}, badge(stateText(a), item.state)),
      h("dt", {}, "Restarts"),
      h("dd", {}, item.restarts ?? 0),
      h("dt", {}, "Timers"),
      h("dd", {}, item.timers ?? 0),
      h("dt", {}, "Kind"),
      h("dd", {}, a.kind === "plugin" ? "WebAssembly plugin: calls only the capabilities you approved" : "Lua script: calls every capability"),
    ),
    h(
      "div",
      // Opens on the newest line.
      { class: "log-mini", "data-tail": "" },
      lines.length ? lines.map((l) => h("div", { class: `lvl-${l.level}` }, `${new Date(l.ts_ms).toTimeString().slice(0, 8)}  ${l.message}`)) : h("div", { class: "meta" }, "No log lines yet."),
    ),
    h(
      "div",
      { class: "buttons" },
      h("button", { class: "btn", onclick: () => actions.showLogs(a.owner) }, icon("terminal", { size: 14 }), "All its logs"),
      enabled
        ? busyButton(`reload:${a.key}`, { class: failed ? "btn primary" : "btn", run: () => actions.send(reloadRequest(a)) }, icon("reload", { size: 14 }), "Reload")
        : null,
      busyButton(
        `enable:${a.key}`,
        { class: enabled ? (failed ? "btn" : "btn danger") : "btn primary", run: () => actions.send(enableRequest(a)) },
        icon("power", { size: 14 }),
        enabled ? "Turn off" : "Turn on",
      ),
    ),
  ];
}

// Settings: drawn from the plugin's [settings] and [settings_ui]; saving
// writes [plugins.<name>] in node.toml and reloads the plugin.

async function loadSettings(a) {
  if (a.kind !== "plugin") return;
  const answer = await actions.quietly({ cmd: "settings", plugin: a.item.name });
  if (answer?.error) view.settingsError[a.item.name] = answer.error;
  else {
    view.settings[a.item.name] = answer;
    delete view.settingsError[a.item.name];
  }
  actions.render();
}

function human(key) {
  const unit = key.match(/^(.*)_(ms|s)$/);
  const base = (unit ? unit[1] : key).replace(/_/g, " ");
  return base.charAt(0).toUpperCase() + base.slice(1) + (unit ? ` (${unit[2]})` : "");
}

const same = (x, y) => JSON.stringify(x) === JSON.stringify(y);

function current(name, s) {
  const draft = view.drafts[name];
  return draft && s.key in draft ? draft[s.key] : s.value;
}

function setDraft(name, s, value) {
  const draft = (view.drafts[name] ??= {});
  if (same(value, s.value)) delete draft[s.key];
  else draft[s.key] = value;
  if (!Object.keys(draft).length) delete view.drafts[name];
  actions.render();
}

// What the user typed into a number or list field, kept as text, so a
// re-render never puts back the old value under a half-typed one ("-", "1.").
const raw = {};
const rawOf = (name, s) => raw[name]?.[s.key];
function setRaw(name, s, text) {
  (raw[name] ??= {})[s.key] = text;
}
function dropRaw(name, key) {
  if (key === undefined) delete raw[name];
  else delete raw[name]?.[key];
}

function validNumber(s, text) {
  const n = Number(text);
  return text.trim() !== "" && Number.isFinite(n) && (s.kind === "float" || Number.isInteger(n));
}

const fieldId = (name, s) => `field-${name}-${s.key}`.replace(/[^A-Za-z0-9_-]/g, "_");

function input(name, s) {
  const value = current(name, s);
  const focus = `setting-${name}-${s.key}`;
  const id = fieldId(name, s);
  switch (s.kind) {
    case "bool":
      return toggle(value, (on) => setDraft(name, s, on), s.label ?? human(s.key), { focus });
    case "integer":
    case "float": {
      const text = rawOf(name, s) ?? String(value);
      const bad = !validNumber(s, text);
      return h("input", {
        type: "text",
        inputmode: s.kind === "float" ? "decimal" : "numeric",
        id,
        class: "num",
        value: text,
        "aria-invalid": bad ? "true" : null,
        title: bad ? (s.kind === "float" ? "Type a number" : "Type a whole number") : null,
        "data-focus": focus,
        oninput: (e) => {
          setRaw(name, s, e.target.value);
          if (validNumber(s, e.target.value)) setDraft(name, s, Number(e.target.value));
          else actions.render();
        },
      });
    }
    case "time":
      return h("input", { type: "time", id, value, "data-focus": focus, onchange: (e) => e.target.value && setDraft(name, s, e.target.value) });
    case "choice":
      return h(
        "select",
        { id, "data-focus": focus, onchange: (e) => setDraft(name, s, e.target.value) },
        // A path reads as its file name; the full path is the title.
        s.choices.map((c) => h("option", { value: c, selected: c === value, title: c }, c === "" ? "None (off)" : c.includes("/") ? c.split("/").pop() : c)),
      );
    case "multi":
      return h(
        "div",
        { class: "multi", role: "group", "aria-labelledby": `${id}-label` },
        s.choices.map((c) =>
          h(
            "button",
            {
              class: value.includes(c) ? "on" : "",
              "aria-pressed": String(value.includes(c)),
              "data-focus": `${focus}-${c}`,
              onclick: () => setDraft(name, s, value.includes(c) ? value.filter((x) => x !== c) : [...value, c]),
            },
            c,
          ),
        ),
      );
    case "list":
      return h("input", {
        type: "text",
        id,
        value: rawOf(name, s) ?? value.join(", "),
        placeholder: "Comma-separated",
        "data-focus": focus,
        oninput: (e) => {
          if (e.isComposing) return;
          setRaw(name, s, e.target.value);
          setDraft(name, s, e.target.value.split(",").map((x) => x.trim()).filter(Boolean));
        },
      });
    case "text":
      return h("input", {
        type: "text",
        id,
        class: "mono",
        value,
        "data-focus": focus,
        oninput: (e) => !e.isComposing && setDraft(name, s, e.target.value),
        oncompositionend: (e) => setDraft(name, s, e.target.value),
      });
    default:
      return h("code", { class: "mono", title: "Edit this one in node.toml" }, JSON.stringify(value));
  }
}

function field(name, s) {
  const value = current(name, s);
  const dirty = view.drafts[name] && s.key in view.drafts[name];
  const wide = s.kind === "multi";
  return h(
    "div",
    { class: `field ${dirty ? "changed" : ""} ${wide ? "wide" : ""}` },
    h(
      "div",
      { class: "field-name" },
      h(
        s.kind === "multi" || s.kind === "bool" ? "div" : "label",
        { class: "label", id: `${fieldId(name, s)}-label`, for: s.kind === "multi" || s.kind === "bool" ? null : fieldId(name, s) },
        s.label ?? human(s.key),
        dirty ? h("span", { class: "sr-only" }, " (changed)") : null,
        s.overridden && !dirty ? h("span", { class: "src", title: "Set in node.toml" }, "node.toml") : null,
      ),
      // The raw key, only when the label says something else.
      s.label ? h("div", { class: "key" }, s.key) : null,
    ),
    h("div", { class: "field-input" }, input(name, s)),
    h(
      "button",
      {
        class: "reset",
        title: `Back to the default: ${JSON.stringify(s.default)}`,
        hidden: same(value, s.default),
        "aria-label": `${s.label ?? human(s.key)}: back to the default`,
        onclick: () => {
          dropRaw(name, s.key);
          setDraft(name, s, s.default);
        },
      },
      icon("reset", { size: 14 }),
    ),
    s.help ? h("div", { class: "help" }, s.help) : null,
  );
}

function tabSettings(a) {
  if (a.kind === "script") return [nothing("Scripts have no settings yet; a script keeps its options at the top of its file.")];
  const name = a.item.name;
  const error = view.settingsError[name];
  const answer = view.settings[name];
  if (!answer) return [error ? h("p", { class: "error" }, error) : nothing("Loading…")];
  const shown = answer.settings.filter((s) => !s.hidden);
  if (!shown.length) return [nothing("This plugin has no [settings].")];
  const plain = shown.filter((s) => !s.advanced);
  const advanced = shown.filter((s) => s.advanced);
  return [
    error ? h("p", { class: "error", role: "alert" }, error) : null,
    plain.length ? h("div", { class: "tile fields" }, plain.map((s) => field(name, s))) : null,
    advanced.length
      ? h(
          "details",
          {
            class: "advanced",
            open: view.advancedOpen.has(name) || plain.length === 0,
            ontoggle: (e) => (e.target.open ? view.advancedOpen.add(name) : view.advancedOpen.delete(name)),
          },
          h("summary", {}, `Advanced (${advanced.length}): paths and addresses`),
          h("div", { class: "tile fields" }, advanced.map((s) => field(name, s))),
        )
      : null,
    h(
      "p",
      { class: "note" },
      icon("info", { size: 14 }),
      h("span", {}, `Defaults come from plugin.toml. A change goes to [plugins.${name}] in node.toml and reloads ${name}.`),
    ),
  ];
}

// Plugins whose settings are being saved.
const saving = new Set();

async function saveSettings(name) {
  if (saving.has(name)) return;
  const sent = { ...view.drafts[name] };
  saving.add(name);
  actions.render();
  const answer = await actions.quietly({ cmd: "set-settings", plugin: name, values: sent });
  saving.delete(name);
  if (answer?.error) {
    view.settingsError[name] = answer.error;
    actions.toast(`Not saved: ${answer.error}`, "error");
  } else {
    view.settings[name] = answer;
    // Keep any edit made while the save ran; drop only what was saved.
    const draft = view.drafts[name] ?? {};
    for (const [key, value] of Object.entries(sent)) {
      if (same(draft[key], value)) {
        delete draft[key];
        dropRaw(name, key);
      }
    }
    if (!Object.keys(draft).length) delete view.drafts[name];
    delete view.settingsError[name];
    const failed = answer.status?.error;
    actions.toast(failed ? `Saved, but ${name}: ${failed}` : `Saved. ${name} reloaded.`, failed ? "error" : "info");
  }
  actions.render();
}

// Unsaved settings stay in view on every tab, so they are not forgotten.
function settingsFooter(a) {
  const name = a.item.name;
  const draft = view.drafts[name];
  if (!draft) return null;
  const n = Object.keys(draft).length;
  const busy = saving.has(name);
  return h(
    "div",
    { class: "drawer-foot" },
    h(
      "span",
      { class: "grow" },
      view.tab === "settings"
        ? h("b", {}, `${n} change${n === 1 ? "" : "s"}`)
        : h("button", { class: "linkish", "data-focus": "settings-review", onclick: () => openApp(a.key, "settings") }, `${n} unsaved setting${n === 1 ? "" : "s"}`),
      h("span", { class: "meta" }, ` · saving reloads ${name}`),
    ),
    h(
      "button",
      {
        class: "btn",
        "data-focus": "settings-discard",
        "aria-disabled": busy ? "true" : null,
        onclick: () => {
          if (busy) return;
          delete view.drafts[name];
          dropRaw(name);
          actions.render();
        },
      },
      "Discard",
    ),
    h(
      "button",
      {
        class: busy ? "btn primary busy" : "btn primary",
        "data-focus": "settings-save",
        "aria-busy": busy ? "true" : null,
        onclick: () => saveSettings(name),
      },
      busy ? "Saving…" : "Save and reload",
    ),
  );
}
