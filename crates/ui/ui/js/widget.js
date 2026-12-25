// A widget's body, on Home and in an app's Now tab: its gauges, its sliders
// (controls.js), then its rows.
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
// like Activity Monitor's CPU history.

import { controlSlider } from "./controls.js";
import { h } from "./dom.js";

const clamp = (n) => Math.min(100, Math.max(0, Number(n) || 0));

function bar(g) {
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
  return h("div", { class: ahead ? "gauge-bar ahead" : "gauge-bar", role: "img", "aria-label": label }, segments, line);
}

const SVG = "http://www.w3.org/2000/svg";
// Slots across the graph: a short history starts at the right edge.
const SLOTS = 120;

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
  const area = svg("polygon", { class: "graph-area", points: `${first},100 ${points.join(" ")} ${SLOTS},100` });
  const line = svg("polyline", { class: "graph-line", points: points.join(" "), "vector-effect": "non-scaling-stroke" });
  const el = svg("svg", { class: "gauge-graph", viewBox: `0 0 ${SLOTS} 100`, preserveAspectRatio: "none", "aria-hidden": "true" });
  el.append(area, line);
  return el;
}

function gauge(g) {
  const history = Array.isArray(g.history) ? g.history : [];
  return h(
    "div",
    { class: "gauge" },
    h("div", { class: "gauge-top" }, h("span", {}, g.label), h("b", {}, g.value)),
    bar(g),
    history.length ? graph(history) : null,
    g.note ? h("p", { class: "gauge-note" }, g.note) : null,
  );
}

// `where` tells apart two places that show the same widget at once.
export function widgetBody(w, owner, where) {
  const gauges = w.gauges ?? [];
  return [
    gauges.length ? h("div", { class: "gauges" }, gauges.map(gauge)) : null,
    w.sliders?.length ? h("div", { class: "sliders" }, w.sliders.map((s) => controlSlider(owner, s, where))) : null,
    w.rows?.length ? h("dl", { class: "widget-rows" }, w.rows.flatMap((r) => [h("dt", {}, r.label), h("dd", {}, r.value)])) : null,
  ];
}
