// A widget's body, on Home and in an app's Now tab: its route, summary,
// split, day or keys, its gauges, its sliders (controls.js), then its rows.
//
// A route (ui.set-route-widget) is 2 to 4 stops, each an icon over a name,
// with a line between each pair. The line's color and dashes show where the
// path works and where it breaks. On Home the route stands alone: the rows
// wait in the drawer. So do these:
// - a summary (ui.set-summary-widget): a few numbers, the list behind them
//   and one of the tile's buttons. The drawer has the graphs and rows instead.
// - a split (ui.set-split-widget): a total, one bar cut into its parts, and
//   a legend.
// - a day (ui.set-day-widget): this device's day, one line per track with a
//   block on it, and a line across at now.
// - keys (ui.set-keys-widget): the app's shortcuts as the user set them, and
//   one of the tile's switches.
//
// A gauge (ui.set-gauge-widget) is a bar across the card: the label and
// value above it, the note under it. The bar is split into `marks` equal
// segments (the hours of a window, the days of a week) and filled to
// `fill` percent. `now` draws a line across it; when the fill runs past
// the line, the fill turns to the warning color: at that pace the limit
// comes before the end of the window.
//
// A graph (ui.set-graph-widget) is a gauge with `history`: up to 120 recent
// values, oldest first. They are drawn under the bar as a filled line, the
// newest at the right edge, so the line scrolls left as samples come in,
// like Activity Monitor's CPU history. A graph is of a load, so from HIGH
// percent it turns to the warning color too.

import { chordKeys } from "./chord.js";
import { controlButton, controlSlider, controlSwitch, playButton } from "./controls.js";
import { h } from "./dom.js";
import { icon } from "./icons.js";

const clamp = (n) => Math.min(100, Math.max(0, Number(n) || 0));

const HIGH = 90;

function bar(g, high) {
  const marks = Math.max(1, Math.min(32, Math.round(g.marks) || 1));
  const fill = clamp(g.fill);
  const now = g.now == null ? null : clamp(g.now);
  const ahead = now !== null && fill > now;
  const label = now === null ? `${fill}%` : `${fill}%, now at ${now}%`;
  const segments = Array.from({ length: marks }, (_, i) => {
    // How much of segment i the fill covers, 0 to 100.
    const part = clamp((fill / 100) * marks * 100 - i * 100);
    const u = h("u");
    u.style.width = `${part}%`;
    return h("i", {}, part > 0 ? u : null);
  });
  const line = now === null ? null : h("b", { class: "now" });
  if (line) line.style.left = `${now}%`;
  return h("div", { class: ahead || high ? "gauge-bar ahead" : "gauge-bar", role: "img", "aria-label": label }, segments, line);
}

const SVG = "http://www.w3.org/2000/svg";
// Samples across the graph: a short history starts at the right edge.
const SLOTS = 120;
const LAST = SLOTS - 1;

function svg(tag, attrs) {
  const el = document.createElementNS(SVG, tag);
  for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, v);
  return el;
}

function graph(history) {
  const values = history.slice(-SLOTS).map(clamp);
  const start = SLOTS - values.length;
  // y runs down: 0 at the top is 100%.
  const points = values.map((v, i) => `${start + i},${100 - v}`);
  if (values.length === 1) points.unshift(`${start - 1},${100 - values[0]}`);
  const first = points[0].split(",")[0];
  const area = svg("polygon", { class: "graph-area", points: `${first},100 ${points.join(" ")} ${LAST},100` });
  const line = svg("polyline", { class: "graph-line", points: points.join(" "), "vector-effect": "non-scaling-stroke" });
  const el = svg("svg", { class: "gauge-graph", viewBox: `0 0 ${LAST} 100`, preserveAspectRatio: "none", "aria-hidden": "true" });
  el.append(area, line);
  return el;
}

function gauge(g) {
  const history = Array.isArray(g.history) ? g.history : [];
  const high = history.length > 0 && clamp(g.fill) >= HIGH;
  return h(
    "div",
    { class: high ? "gauge high" : "gauge" },
    h("div", { class: "gauge-top" }, h("span", {}, g.label), h("b", {}, g.value)),
    bar(g, high),
    history.length ? graph(history) : null,
    g.note ? h("p", { class: "gauge-note" }, g.note) : null,
  );
}

const TONES = { ok: "working", warn: "not ready", error: "broken", idle: "off" };
const tone = (t) => (t in TONES ? t : "idle");

function route(r) {
  const stops = r.stops ?? [];
  const hops = r.hops ?? [];
  // Read out as "Mac to US-NY-837: working, 38 ms. US-NY-837 to …".
  const label = hops
    .map((hop, i) => `${stops[i]?.label} to ${stops[i + 1]?.label}: ${TONES[tone(hop.tone)]}${hop.value ? `, ${hop.value}` : ""}`)
    .join(". ");
  const line = stops.flatMap((s, i) => [
    i ? h("span", { class: `route-hop ${tone(hops[i - 1]?.tone)}` }, h("b", {}, hops[i - 1]?.value ?? "")) : null,
    h("span", { class: "route-stop" }, icon(s.icon, { size: 17 })),
  ]);
  return h(
    "div",
    { class: "route" },
    h(
      "div",
      { role: "img", "aria-label": label },
      h("div", { class: "route-line" }, line),
      h("div", { class: "route-labels" }, stops.map((s) => h("span", { title: s.label }, s.label))),
    ),
    h("div", { class: "route-foot" }, h("span", { class: `route-note ${tone(r.tone)}` }, r.note), r.detail ? h("span", {}, r.detail) : null),
  );
}

// Clicks on a control in a card must not open the app, but Esc and the
// hub's own shortcuts still reach it.
function control(cls, ...children) {
  return h("div", { class: cls, onclick: (e) => e.stopPropagation(), onkeydown: (e) => (e.key === "Enter" || e.key === " ") && e.stopPropagation() }, ...children);
}

function summary(s, a) {
  const button = a.tile?.buttons.find((b) => b.id === s.button_id);
  return h(
    "div",
    { class: "summary" },
    h("dl", { class: "stats" }, (s.stats ?? []).map((x) => h("div", {}, h("dt", {}, x.label), h("dd", { class: tone(x.tone) }, x.value)))),
    s.bars?.length
      ? h(
          "div",
          { class: "summary-bars" },
          s.heading ? h("p", { class: "summary-heading" }, s.heading) : null,
          s.bars.map((b) => {
            const fill = h("i");
            fill.style.width = `${clamp(b.fill)}%`;
            return h(
              "div",
              {},
              h("div", { class: "summary-line" }, h("span", { class: "summary-name", title: b.label }, b.label), h("b", {}, b.value), b.note ? h("span", { class: "meta" }, b.note) : null),
              h("div", { class: "summary-track", "aria-hidden": "true" }, fill),
            );
          }),
        )
      : null,
    button ? control("buttons", controlButton(a.owner, button)) : null,
  );
}

function split(s) {
  const parts = s.parts ?? [];
  return h(
    "div",
    { class: "split" },
    h("p", { class: "split-total" }, h("b", {}, s.value), h("span", {}, s.note)),
    h(
      "div",
      { class: "split-bar", "aria-hidden": "true" },
      parts.map((p) => {
        const block = h("i");
        block.style.flexGrow = String(clamp(p.share));
        return block;
      }),
    ),
    h("dl", { class: "split-parts" }, parts.map((p) => h("div", {}, h("dt", {}, h("i"), p.label), h("dd", {}, p.value)))),
  );
}

const MINUTES = 1440;
const timeOf = (m) => `${String(Math.floor((m % MINUTES) / 60)).padStart(2, "0")}:${String(m % 60).padStart(2, "0")}`;

function dayTrack(t, now) {
  const at = (m) => `${(m / MINUTES) * 100}%`;
  // A block that runs past midnight shows at both ends of the line.
  const blocks = t.start === t.end ? [] : t.start < t.end ? [[t.start, t.end]] : [[t.start, MINUTES], [0, t.end]];
  const inside = blocks.some(([from, to]) => now >= from && now < to);
  const line = h("u");
  line.style.left = at(now);
  return h(
    "div",
    {},
    h("div", { class: "gauge-top" }, h("span", {}, t.label), h("b", {}, t.value)),
    h(
      "div",
      { class: `day-line${inside ? " inside" : ""}`, role: "img", "aria-label": blocks.length ? `${timeOf(t.start)} to ${timeOf(t.end)} your time${inside ? ", now" : ""}` : "Hours not known" },
      blocks
        .filter(([from, to]) => to > from)
        .map(([from, to]) => {
          const block = h("i");
          block.style.left = at(from);
          block.style.width = at(to - from);
          return block;
        }),
      line,
    ),
  );
}

function day(d, where) {
  return h(
    "div",
    { class: "day" },
    (d.tracks ?? []).map((t) => dayTrack(t, d.now)),
    h("div", { class: "day-scale", "aria-hidden": "true" }, h("span", {}, "your midnight"), h("span", {}, "noon"), h("span", {}, "midnight")),
    d.note && where !== "home" ? h("p", { class: "gauge-note" }, d.note) : null,
  );
}

function keys(k, a, where) {
  // In the drawer the switch is with the others, under Switches.
  const sw = where === "home" ? a.tile?.switches.find((x) => x.id === k.switch_id) : null;
  return h(
    "div",
    { class: "keys" },
    (k.hints ?? []).map((hint) => {
      const chord = a.item.hotkeys?.[hint.hotkey_id];
      return h(
        "div",
        { class: "keys-row" },
        h("span", { class: "grow" }, hint.label),
        chord ? h("span", { class: "keycaps" }, chordKeys(chord).map((key) => h("kbd", {}, key))) : h("span", { class: "meta" }, "No shortcut"),
      );
    }),
    sw ? h("div", { class: "keys-row keys-switch" }, h("span", { class: "grow" }, sw.label || sw.id), control("stop", controlSwitch(a.owner, sw, where))) : null,
  );
}

function sliders(a, where) {
  const w = a.widget;
  const play = a.tile?.switches.find((sw) => sw.id === w.play_id);
  const list = h("div", { class: "sliders" }, w.sliders.map((s) => controlSlider(a.owner, s, where, { stacked: !!play })));
  return play ? h("div", { class: "player" }, playButton(a.owner, play, where), list) : list;
}

// What stands alone on the Home card, first match wins.
const FACES = [
  ["route", (a) => route(a.widget.route)],
  ["summary", (a) => summary(a.widget.summary, a)],
  ["split", (a) => split(a.widget.split)],
  ["day", (a, where) => day(a.widget.day, where)],
  ["keys", (a, where) => keys(a.widget.keys, a, where)],
];

const faceOf = (w) => FACES.find(([key]) => w?.[key]);
export const hasFace = (w) => !!faceOf(w);

// `where` tells apart two places that show the same widget at once: "home"
// or "drawer".
export function widgetBody(a, where) {
  const w = a.widget;
  const [name, face] = faceOf(w) ?? [];
  if (face && where === "home") return [face(a, where)];
  const gauges = w.gauges ?? [];
  // The drawer has the long form of a summary, when there is one.
  const long = name === "summary" && (gauges.length || w.rows?.length);
  return [
    face && !long ? face(a, where) : null,
    gauges.length ? h("div", { class: "gauges" }, gauges.map(gauge)) : null,
    w.sliders?.length ? sliders(a, where) : null,
    w.rows?.length ? h("dl", { class: "widget-rows" }, w.rows.flatMap((r) => [h("dt", {}, r.label), h("dd", {}, r.value)])) : null,
  ];
}
