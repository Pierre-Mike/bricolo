-- sound_mixer.lua: shows the volume of each app that plays sound in the hub.
--
-- Every 3 s it asks the sound-mixer sidecar (port 8808) which apps play and
-- how loud. The widget lists them; the controls mute them all or put every app
-- back to full volume. The volume of one app is set in the sidecar's menu bar
-- item, since a tile has no slider.

local BASE = "http://127.0.0.1:8808"
local POLL_MS = 3000
local MAX_ROWS = 16 -- what a widget holds

-- ---------- pure helpers: no bricolo calls ----------

-- The capture state on the first line, then id, volume, muted and name per
-- line, separated by tabs.
local function parse_apps(body)
  local first, rest = string.match(body or "", "^([^\n]*)\n?(.*)$")
  local mixer = { capture = first, apps = {} }
  for line in string.gmatch(rest, "[^\n]+") do
    local id, volume, muted, name = string.match(line, "^([^\t]+)\t(%d+)\t([01])\t(.*)$")
    if id then
      mixer.apps[#mixer.apps + 1] = { id = id, volume = tonumber(volume), muted = muted == "1", name = name }
    end
  end
  return mixer
end

local function rows(mixer)
  local out = {}
  for i, app in ipairs(mixer.apps) do
    if i == MAX_ROWS and #mixer.apps > MAX_ROWS then
      out[i] = { label = "and " .. (#mixer.apps - MAX_ROWS + 1) .. " more", value = "" }
      break
    end
    out[i] = { label = app.name, value = app.muted and "muted" or (app.volume .. "%") }
  end
  if #out == 0 then
    out[1] = { label = "No app is playing sound", value = "" }
  end
  return out
end

local function all_muted(mixer)
  for _, app in ipairs(mixer.apps) do
    if not app.muted then
      return false
    end
  end
  return #mixer.apps > 0
end

local function status(mixer)
  if mixer.capture == "waiting" then
    return "no sound arrives: check System Audio Recording"
  end
  return #mixer.apps == 1 and "1 app playing" or (#mixer.apps .. " apps playing")
end

-- ---------- bricolo calls ----------

local shown = nil -- the last answer drawn
local busy = false
local on_switch, on_button

local function tile(text, muted)
  local ok, err = bricolo.ui.set_tile({
    title = "Sound mixer",
    status = text,
    switches = { { id = "mute", label = "Mute all", on = muted } },
    buttons = { { id = "reset", label = "Reset" } },
    on_switch = on_switch,
    on_button = on_button,
  })
  if not ok then
    bricolo.log.warn("cannot set the tile: " .. err)
  end
end

local function call(method, path, body)
  local response, err = bricolo.http.request({
    url = BASE .. path,
    method = method,
    headers = { ["content-type"] = "application/json" },
    body = body,
    timeout_ms = 10000,
  })
  if not response then
    return nil, "cannot reach the sound-mixer sidecar: " .. err
  end
  if response.status >= 400 then
    return nil, "sound-mixer sidecar " .. response.status .. ": " .. response.body
  end
  return response.body
end

local function refresh()
  if busy then
    return
  end
  busy = true
  local body, err = call("GET", "/apps?format=lines")
  busy = false
  if not body then
    if shown ~= false then
      bricolo.log.warn(err)
      tile("the sidecar does not answer", false)
      bricolo.ui.clear_widget()
    end
    shown = false
    return
  end
  if body == shown then
    return
  end
  shown = body
  local mixer = parse_apps(body)
  tile(status(mixer), all_muted(mixer))
  bricolo.ui.set_widget({ title = "Sound mixer", rows = rows(mixer) })
end

local function write(path, body)
  local ok, err = call("POST", path, body)
  if not ok then
    bricolo.log.warn(err)
  end
  shown = nil -- draw again, also when the switch has to go back
  refresh()
end

on_switch = function(_, on)
  write("/mute", on and '{"muted": true}' or '{"muted": false}')
end

on_button = function()
  write("/reset", "{}")
end

refresh()
bricolo.timer.every(POLL_MS, refresh)

-- Exposed for tests run outside the node.
return { parse_apps = parse_apps, rows = rows, all_muted = all_muted, status = status }
