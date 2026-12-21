# Why "app" and "widget" are confusing in the hub

A review of the hub as the dev preview draws it (`just hub-dev`, the fixtures in `crates/ui/dev/fixtures.js`), the front-end code (`home.js`, `apps.js`, `widget.js`) and the docs. Nobody has tested it with users yet. The last section says how to do that.

## The short answer

One plugin or script shows up as up to five separate things, under four names, in three places. Users think in apps. The hub makes them learn the API instead: tile, widget, pin, panel. And the two places where an app appears, Home and Apps, both draw it as the same kind of card, but the cards do different things.

## What a user sees today

Take voice-agent:

| Where | What it shows | Its name there |
|---|---|---|
| Apps view, card | state dot, status text, the Call switch, a shortcut, "5" controls | `voice-agent` |
| Drawer, Now tab | status text in a box titled "Voice agent", then the widget | "Voice agent", "Voice agent speed" |
| Drawer, Controls tab | the Call switch again, with Pin, and 4 buttons | "Voice agent" |
| Home, Pinned | the Call switch, if pinned | the switch label, with `voice-agent` as a link |
| Home, Widgets | the speed numbers | "Voice agent speed", with `voice-agent` as a link |

That is three names for one thing (`voice-agent`, "Voice agent", "Voice agent speed"), and two Home sections that split the app in half.

## Findings

1. **The hub has no single idea of an app.** The node exposes a tile (status text, switches, buttons) and a widget (rows, gauges, graphs). The hub draws each one where it fits best, so the app never appears whole. The Apps card takes the status text and one switch from the tile, and the first widget row when there is no status. Home takes the widget and the pinned switches, in separate sections. Only the drawer shows everything, spread over two tabs.

2. **Two cards look the same and behave differently.** An app card and a widget card share the `tile` class, size and border. A click anywhere on an app card opens the drawer. A widget card does nothing, except for a small link in its corner. People learn one card and then the other one breaks that habit.

3. **A widget's title differs from its app's name.** "This Mac" belongs to `mac-status`, "Voice agent speed" to `voice-agent`, "Claude usage" to `claude-usage`. Each widget card shows both names, so the reader has to work out that they are one thing.

4. **There are two ways to put something on Home, with two words.** A switch gets "Pin" in the Controls tab. A widget gets "Show this widget on Home" in the Now tab. Both do the same job: choose what shows on Home.

5. **Home has three jobs, and the dashboard comes last.** Set up this Mac, Needs attention and Widgets share one page. In a 900 px window the first widget starts at the bottom edge. Home reads as an admin page, so widgets feel like an add-on rather than the reason to open the hub.

6. **"Plugins" and "Scripts" are a build detail.** The Apps filter, the `.lua` suffix on names and the script icon tell users how an app was made. That matters when you fix one, not when you use it.

7. **The card footer counter is unclear.** The toggle icon with a number (8 on brown-noise, 13 on world-clock) reads as a view count or an eye. It counts controls.

8. **The docs still name a view that no longer exists.** `wit/ui.wit`, `docs/scripts.md`, `docs/design.md`, `docs/ui.md` and the create-bricolo-app skill say the widget shows in "the hub's Widgets view". Today it shows on Home. So app authors get the same split model the users get.

## Proposal: one app, one card

Make the app the only unit. Its card is its widget.

- **Home is where you use apps.** One card per app the user chose to show. The card holds the app's name, its status text, its gauges and rows, its main switch and any pinned controls. A click on the card opens the drawer, the same as on Apps. "Show on Home" is one choice per app, replacing both Pin and "Show this widget on Home". An app with no widget still gets a small card with its status and switch.
- **Apps is where you manage apps.** A dense list, one row per app: state, name, status text, shortcuts, on or off. No widgets here. Plugin or script moves into the drawer's Health tab.
- **Setup and problems leave the dashboard.** Needs attention becomes one line at the top of Home ("4 things need attention", opening a list). Set up this Mac becomes a checklist that opens on first run and then lives in the Library.
- **One name per app.** The card title is the app's display name. A widget title becomes a section heading inside the card, or goes away.
- **The drawer merges Now and Controls into one Overview tab.** Users then see what the app shows and what it can do in one place.

The WIT can stay as it is. `set-tile` and `set-widget` keep working, and the hub draws both into the one card. Only the docs change: "the widget is the values on your app's card".

### What it costs

- Apps with large widgets, like mac-status with three graphs, need a card that can span two columns.
- Users who liked keeping a switch without its widget lose that. A per-app setting for "compact card" covers it.
- `home.js` and `apps.js` change a lot. `widget.js`, `controls.js` and the node stay as they are.

## How to check it with users

The dev hub already runs on fake data, so both versions can be tested side by side without a node.

1. **Task test, 5 people, 20 minutes each.** Use the current hub and a prototype of the proposal, half of the people starting with each. Tasks:
   - How busy is the CPU right now?
   - Turn on brown noise.
   - Put the voice-agent Call switch where you can reach it fast.
   - Change voice-agent's voice.
   - Something is broken. Fix it.

   Record whether each task succeeded, the time it took and the first click.
2. **Naming check.** Show a voice-agent card and its widget and ask: "Are these the same thing? What would you call each?"
3. **Five-second test on Home.** Show it for five seconds, then ask what the page is for.

Success means people find the CPU and the Call switch on the first click, and say "one thing" in the naming check.

## The prototype

The hub has the proposal behind a layout switch, so both versions run from the same fake data:

```sh
just hub-dev
```

Cards is now the default layout. Open `http://localhost:8770/dev/hub.html` for it and `?layout=classic` for the old hub; `?layout=cards` switches back. The hub remembers a layout picked this way. The prototype lives in `crates/ui/ui/js/cards.js`, the Overview tab in `apps.js`, and its styles at the end of `hub.css`. It changes nothing for the node or the plugin API.

What it does:

- Home shows one card per app, with its status, its widget, its only switch, and any other switches you added to the card. Graph widgets take two columns. Problems and setup fold into one line each above the cards.
- An app is on Home by default when it has a widget or a switch. Show on Home, in the drawer's Overview tab, changes that.
- Apps is a list: name, status or first value, shortcuts and a Home badge.
- Each app has one name everywhere ("voice-agent" reads "Voice agent"). The drawer's tabs are Overview, Settings, Shortcuts and Health.
