# Ask for an app

Type what you want on the hub's Home, such as "show my battery and warn me at 20%". Claude writes the app, bricolo shows you what it can reach, and you decide whether to add it.

## Connect Claude

bricolo runs the Claude Code you already have, with your own sign-in. If it's missing, too old or signed out, Home shows the command that fixes it and a Check again button. You don't give bricolo a key.

What you ask, the drafts and Claude's reading of bricolo's reference go to Anthropic, as they do whenever you use Claude Code. Each turn counts against your plan or your API credit.

## From request to app

1. Claude reads how bricolo works and writes one [Lua script](scripts.md) with a list of what it needs. If it has to know something first, it asks on the card.
2. The node checks the draft. When something is wrong, it goes back to Claude, up to three times.
3. The card says what the app does and what it can reach. The lines that deserve a second look come first, with a warning sign. See the code shows the whole script.
4. Add app installs exactly the draft you saw. If the app fails to start, bricolo takes it out and sends the error to Claude. The fixed draft needs a new yes from you.

Change it asks for a new version of the same app. The card marks any access the app didn't have before as New. Undo puts back the version before, or removes the app when there was none. Both are also in the app's drawer. bricolo won't undo over a script you edited by hand since.

Claude works on two requests at a time.

## What it can't build

Apps from the Ask box are scripts. They can show a [widget](ui.md#the-ui-capability) and controls, and they can call a sidecar you already run, through `http`. They can't bring a new sidecar or a plugin. For those, use a coding agent with the [create-bricolo-app skill](apps.md#writing-apps-with-a-coding-agent).

## What keeps you safe

Claude never installs or runs anything. It works in one draft folder, `<data>/builds/<id>/`, with tools that read and write files there. It has no shell, and your MCP servers are left out. This depends on Claude Code's `--restricted` option, so bricolo refuses a version without it.

The app gets only what its card lists. The list is a `<name>.toml` next to the script, and the node checks every call against it, as it does for plugins ([Limiting a script](scripts.md#limiting-a-script)). A draft that asks for bricolo's own config or data folder is refused, because an app that could write there could give itself more access.

Some access is wide by nature. A program an app may run has your own access, and an app that can press keys can do what you can do at the keyboard. Read those lines before you add the app.

## Settings

In `node.toml`; all are optional:

```toml
[builder]
command = "~/.local/bin/claude"   # default: [claude-code] command, else "claude" on PATH
model = "sonnet"                  # default: Claude Code's own
max_budget_usd = 3                # the most one turn may cost, at API prices
```

Each request is `<data>/builds/<id>.json`, with its draft in the folder of the same name. Discard deletes both.
