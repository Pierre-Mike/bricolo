# Domain

bricolo runs personal desktop automations on a node. People build them as scripts and plugins that call one standard library, plus sidecars for work the node can't run itself.

### Runtime

**Node**:
One running `bricolo run` process on a device, which loads scripts and plugins and supervises sidecars.

**Capability**:
One interface of the `bricolo:stdlib` standard library, such as `hotkey`, `clipboard` or `ui`, that scripts and plugins call.

**App**:
One or more scripts or plugins, plus the sidecars they call, that together do one job for the user.

### Parts of an app

**Script**:
One Lua 5.4 file in `scripts/` that the node reloads on save. It's trusted with every capability, unless a `<name>.toml` next to it limits it to what that file lists.
_Avoid_: lua plugin, lua plugins

**Plugin**:
A sandboxed WebAssembly component built from a Rust crate, which can call only the capabilities its `plugin.toml` declares and the user approved at install.
_Avoid_: wasm script, wasm scripts

**Sidecar**:
A local HTTP server in any language, listed under `[sidecars.<name>]` in `node.toml`, that the node starts, health-checks, restarts and stops. Scripts and plugins call it through `http`; it never calls the standard library.
_Avoid_: model server, model servers

### What the user sees

**Hub**:
The `bricolo-ui` window that shows Home, the apps, sidecars, the library, mesh peers and logs.

**Home**:
The hub's first view: one line for what needs attention, one for setting up the Mac, then a card for each app the user shows there.

**Controls**:
The status line, switches and buttons a script or plugin shows inside its card through the `ui` capability. The WIT and the code call them a `tile` (`set-tile`).

**Widget**:
A view of a value worth glancing at, such as the time in other cities or the battery level, shown on the app's card on Home and in its drawer's Overview. It can have sliders, such as a volume, and can name one of the app's controls for the hub to draw inside it. Most apps have none.

**Card**:
The hub's box for one plugin or script on Home: its name and state, its status line, its widget, its main switch and the switches the user added to it. A click opens its drawer. The Apps view shows each app as a row instead.
_Avoid_: plugin tile, plugin tiles, script tile, script tiles

**Drawer**:
The part of the hub that slides in over Home or the Apps view for one plugin or script, with the tabs Overview, Settings, Shortcuts and Health.

**Setting**:
One key of a plugin's `[settings]` in `plugin.toml`, passed to `init` and overridden per node in `[plugins.<name>]` of `node.toml`, through the drawer's Settings tab or by hand. A setting changes how an app behaves; controls act now.

**Panel**:
A floating window a script or plugin shows through the `ui` capability: a caption, toast, choice list or review.
_Avoid_: popup, popups
