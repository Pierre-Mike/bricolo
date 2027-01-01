// Ask: the box on Home that turns a sentence into an app, and a card for
// each request. Claude writes a draft; the card says what it does and what
// it may reach, and nothing is installed before Add. The node does the work
// (crates/node/src/builder.rs); its status lists the requests as `builds`.

import { h } from "./dom.js";
import { icon } from "./icons.js";
import { actions, apps, displayName, model } from "./store.js";

const EXAMPLES = ["Show a countdown to 6 pm on Home", "A shortcut that saves my clipboard to a daily note", "Remind me to stand up every hour"];

// What the user typed, kept here because each status redraws the view.
let text = "";
const replies = new Map();
// Requests whose reply box, or code, is open.
const replying = new Set();
const code = new Map();
// Closed requests brought back by Change in an app's drawer.
const reopened = new Set();

// The last `ai-check` answer, and whether one is on its way.
let ai = null;
let checking = false;

async function checkAi() {
  if (checking) return;
  checking = true;
  const answer = await actions.quietly({ cmd: "ai-check" });
  checking = false;
  // An older node does not know the question: no box to show.
  ai = "ready" in (answer ?? {}) ? answer : { ready: false, unknown: true };
  actions.render();
}

// The user may have signed in from a terminal meanwhile.
window.addEventListener("focus", () => {
  if (ai && !ai.ready && !ai.unknown && model.connected) checkAi();
});

const builds = () => model.status?.builds ?? [];

// A text box that sends on Enter, with Shift+Enter for a new line.
function box({ value, placeholder, label, focus, button, oninput, onsend }) {
  const send = h("button", { class: "btn primary", disabled: !value.trim(), onclick: () => onsend() }, button);
  const area = h("textarea", {
    rows: 1,
    placeholder,
    "aria-label": label,
    "data-focus": focus,
    maxlength: "4000",
    oninput: (e) => {
      oninput(e.target.value);
      send.disabled = !e.target.value.trim();
    },
    onkeydown: (e) => {
      if (e.key !== "Enter" || e.shiftKey || e.isComposing) return;
      e.preventDefault();
      if (e.target.value.trim()) onsend();
    },
  });
  area.value = value;
  return h("div", { class: "ask-box" }, area, send);
}

async function ask() {
  const asked = text;
  text = "";
  const answer = await actions.send({ cmd: "ask", text: asked });
  // Give the words back when the node refused them.
  if (!answer || answer.error) text = text || asked;
  actions.render();
}

async function reply(b) {
  const said = replies.get(b.id) ?? "";
  replies.delete(b.id);
  const answer = await actions.send({ cmd: "ask-reply", id: b.id, text: said });
  if (!answer || answer.error) replies.set(b.id, said);
  else {
    replying.delete(b.id);
    code.delete(b.id);
  }
  actions.render();
}

// Not ready: what is wrong and the command that fixes it.
function connect() {
  return h(
    "div",
    { class: "ask-connect" },
    h("span", { class: "grow" }, h("b", {}, "Connect Claude to build apps here. "), ai.problem),
    ai.fix ? h("code", {}, ai.fix) : null,
    ai.fix
      ? h(
          "button",
          {
            class: "btn sm",
            onclick: () => navigator.clipboard.writeText(ai.fix).then(() => actions.toast("Copied. Paste it in a terminal."), (e) => actions.toast(`Could not copy: ${e}`, "error")),
          },
          "Copy command",
        )
      : null,
    h("button", { class: "btn sm", disabled: checking, onclick: () => { checkAi(); actions.render(); } }, checking ? "Checking…" : "Check again"),
  );
}

function accessList(access) {
  if (!access.length) return h("p", { class: "meta" }, "It needs no access to anything.");
  return h(
    "ul",
    { class: "ask-access" },
    access.map((a) => h("li", { class: a.care ? "care" : "" }, icon(a.care ? "alert" : "check", { size: 13 }), h("span", {}, a.text), a.new ? h("span", { class: "badge" }, "New") : null)),
  );
}

async function toggleCode(b) {
  if (code.has(b.id)) code.delete(b.id);
  else {
    const answer = await actions.send({ cmd: "ask-code", id: b.id });
    if (answer && !answer.error) code.set(b.id, { rev: b.rev, ...answer });
  }
  actions.render();
}

const act = (label, onclick, kind = "") => h("button", { class: `btn sm ${kind}`, onclick }, label);

function buttons(b) {
  const change = act(b.state === "failed" ? "Try again" : "Change it", () => {
    replying.add(b.id);
    actions.render();
    document.querySelector(`[data-focus="reply:${b.id}"]`)?.focus();
  });
  const close = (label) =>
    act(label, async () => {
      reopened.delete(b.id);
      replying.delete(b.id);
      code.delete(b.id);
      await actions.send({ cmd: "ask-close", id: b.id });
      actions.render();
    }, "ghost");
  const undo = b.can_undo ? act("Undo", () => actions.send({ cmd: "ask-undo", id: b.id })) : null;
  const canReply = !replying.has(b.id) && b.state !== "asking";
  switch (b.state) {
    case "working":
      return [act("Stop", () => actions.send({ cmd: "ask-stop", id: b.id }))];
    case "ready":
      return [
        act(b.app ? "Update app" : "Add app", () => actions.send({ cmd: "ask-add", id: b.id, rev: b.rev }), "primary"),
        canReply ? change : null,
        act(code.has(b.id) ? "Hide the code" : "See the code", () => toggleCode(b), "ghost"),
        close("Discard"),
      ];
    case "added":
      return [canReply ? change : null, undo, close("Done")];
    case "asking":
    case "failed":
      return [canReply ? change : null, undo, close(b.app ? "Done" : "Discard")];
    case "removed":
      return [close("Done")];
    default:
      return [];
  }
}

const named = (name) => displayName({ item: { name } });

function title(b) {
  switch (b.state) {
    case "working":
      return `${b.step || "Working"}…`;
    case "adding":
      return `Adding ${named(b.draft?.name ?? "it")}…`;
    case "ready":
      return named(b.draft.name);
    case "added":
      return `${named(b.app)} is on`;
    case "asking":
      return "Claude has something to say";
    case "removed":
      return "Taken out";
    default:
      return "That did not work";
  }
}

function card(b) {
  const busy = b.state === "working" || b.state === "adding";
  const shown = code.get(b.id);
  const open = b.state === "asking" || replying.has(b.id);
  return h(
    "article",
    { class: `tile ask-card ${b.state}`, "aria-label": `Request: ${b.request}`, "aria-busy": busy ? "true" : null },
    h("p", { class: "ask-request meta", title: b.request }, `“${b.request}”`),
    h("h3", { "aria-live": "polite" }, busy ? h("span", { class: "ask-spin", "aria-hidden": "true" }) : null, title(b)),
    b.state === "ready" ? h("p", {}, b.draft.description) : null,
    b.message && b.message !== b.draft?.description ? h("p", { class: b.state === "failed" ? "error-text" : "ask-message" }, b.message) : null,
    b.state === "ready" ? [h("div", { class: "meta ask-label" }, b.app ? "After this update it can:" : "It will be able to:"), accessList(b.draft.access)] : null,
    // Code of an older draft says nothing about this one.
    shown && shown.rev === b.rev && b.state === "ready" ? h("pre", { class: "ask-code", tabindex: "0" }, `${shown.limits.trim()}\n\n${shown.source.trim()}`) : null,
    open && !busy
      ? box({
          value: replies.get(b.id) ?? "",
          placeholder: b.state === "asking" ? "Answer" : "What should be different?",
          label: b.state === "asking" ? "Answer Claude" : "What should be different?",
          focus: `reply:${b.id}`,
          button: "Send",
          oninput: (v) => replies.set(b.id, v),
          onsend: () => reply(b),
        })
      : null,
    h("div", { class: "buttons" }, buttons(b)),
  );
}

export function renderAsk() {
  if (!ai && !checking) checkAi();
  if (!ai || ai.unknown) return null;
  const list = builds().filter((b) => !b.closed || reopened.has(b.id));
  return h(
    "section",
    { class: "ask", "aria-label": "Ask for an app" },
    ai.ready
      ? box({
          value: text,
          placeholder: "Ask for an app, such as “show my battery and warn me at 20%”",
          label: "Ask for an app",
          focus: "ask",
          button: "Build it",
          oninput: (v) => (text = v),
          onsend: ask,
        })
      : connect(),
    ai.ready && !apps().length && !list.length
      ? h(
          "div",
          { class: "ask-examples" },
          EXAMPLES.map((e) =>
            h("button", { class: "btn sm ghost", onclick: () => { text = e; actions.render(); document.querySelector('[data-focus="ask"]')?.focus(); } }, e),
          ),
        )
      : null,
    list.map(card),
  );
}

// For the drawer of an app that was asked for: change it, or undo.
export function askedFor(a) {
  const b = a.kind === "script" ? builds().find((x) => x.app === a.item.name) : null;
  if (!b) return null;
  return h(
    "div",
    { class: "tile" },
    h("div", { class: "meta" }, "You asked for"),
    h("p", { class: "ask-message" }, `“${b.request}”`),
    h(
      "div",
      { class: "buttons" },
      act("Change it", () => {
        reopened.add(b.id);
        replying.add(b.id);
        actions.go("home");
        document.querySelector(`[data-focus="reply:${b.id}"]`)?.focus();
      }),
      b.can_undo && b.state !== "working" ? act("Undo last change", () => actions.send({ cmd: "ask-undo", id: b.id })) : null,
    ),
  );
}

// A node that restarted may find another Claude.
export function askReset() {
  ai = null;
}
