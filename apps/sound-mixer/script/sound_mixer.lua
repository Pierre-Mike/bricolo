-- sound_mixer.lua: a volume slider and a mute button in the hub for each app
-- that plays sound.
--
-- Every second it asks the sound-mixer sidecar (port 8808) which apps play and
-- how loud. The widget has a slider per app; the controls mute them all or put
-- every app back to full volume.

local BASE = "http://127.0.0.1:8808"
local POLL_MS = 1000
local MAX_SLIDERS = 16 -- what a widget holds
local SETTINGS = "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"

-- ---------- pure helpers: no bricolo calls ----------

-- The capture state on the first line, then id, volume, muted, name and error
-- per line, separated by tabs. The error is empty when all is well.
local function parse_apps(body)
  local first, rest = string.match(body or "", "^([^\n]*)\n?(.*)$")
  local mixer = { capture = first, apps = {} }
  for line in string.gmatch(rest, "[^\n]+") do
    local id, volume, muted, name, err = string.match(line, "^([^\t]+)\t(%d+)\t([01])\t([^\t]*)\t?(.*)$")
    if id then
      mixer.apps[#mixer.apps + 1] = { id = id, volume = tonumber(volume), muted = muted == "1", name = name, error = err }
    end
  end
  return mixer
end

local function sliders(mixer)
  local out = {}
  for i = 1, math.min(#mixer.apps, MAX_SLIDERS) do
    local app = mixer.apps[i]
    out[i] = { id = app.id, label = app.name, value = app.volume, muted = app.muted }
    if app.error ~= "" then
      out[i].note = "At normal volume: " .. app.error
    end
  end
  return out
end

local function rows(mixer)
  if #mixer.apps == 0 then
    return { { label = "No app is playing sound", value = "" } }
  elseif #mixer.apps > MAX_SLIDERS then
    return { { label = "and " .. (#mixer.apps - MAX_SLIDERS) .. " more", value = "" } }
  end
  return {}
end

local function quote(s)
  return '"' .. string.gsub(s, '[%c"\\]', function(c)
    return string.format("\\u%04x", string.byte(c))
  end) .. '"'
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
    return "No sound reaches the mixer: allow bricolo node under System Audio Recording, then restart the node"
  end
  return #mixer.apps == 1 and "1 app playing" or (#mixer.apps .. " apps playing")
end

-- ---------- bricolo calls ----------

local shown = nil -- the last answer drawn
local busy = false
local writes = 0 -- an answer read before the latest write is stale
local wanted = {} -- app id -> the newest slider state not sent yet
local moving = {} -- app id -> true while its loop below runs
local on_switch, on_button, on_slider

local function tile(text, muted, waiting)
  local buttons = { { id = "reset", label = "Reset" } }
  if waiting then
    buttons[2] = { id = "settings", label = "Open System Settings" }
  end
  local ok, err = bricolo.ui.set_tile({
    title = "Sound mixer",
    status = text,
    switches = { { id = "mute", label = "Mute all", on = muted } },
    buttons = buttons,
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
  local at = writes
  local body, err = call("GET", "/apps?format=lines")
  busy = false
  if at ~= writes then
    return
  end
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
  tile(status(mixer), all_muted(mixer), mixer.capture == "waiting")
  local ok, why = bricolo.ui.set_widget({ title = "Sound mixer", sliders = sliders(mixer), rows = rows(mixer), on_slider = on_slider })
  if not ok then
    bricolo.log.warn("cannot set the widget: " .. why)
  end
end

local function send(path, body)
  writes = writes + 1
  local ok, err = call("POST", path, body)
  if not ok then
    bricolo.log.warn(err)
  end
  writes = writes + 1
  shown = nil -- draw again, also when a switch or slider has to go back
end

local function write(path, body)
  send(path, body)
  refresh()
end

-- A drag calls this many times a second, and calls can overlap. One loop per
-- app sends the newest state, so an older volume never lands last.
on_slider = function(id, volume, muted)
  wanted[id] = string.format('{"id": %s, "volume": %d, "muted": %s}', quote(id), volume, tostring(muted == true))
  writes = writes + 1
  if moving[id] then
    return
  end
  moving[id] = true
  while wanted[id] do
    local body = wanted[id]
    wanted[id] = nil
    send("/apps", body)
  end
  moving[id] = nil
  refresh()
end

on_switch = function(_, on)
  write("/mute", on and '{"muted": true}' or '{"muted": false}')
end

on_button = function(id)
  if id == "settings" then
    local ok, err = bricolo.app.open_url(SETTINGS)
    if not ok then
      bricolo.log.warn("cannot open System Settings: " .. err)
    end
    return
  end
  write("/reset", "{}")
end

refresh()
bricolo.timer.every(POLL_MS, refresh)

-- Exposed for tests run outside the node.
return { parse_apps = parse_apps, sliders = sliders, rows = rows, quote = quote, all_muted = all_muted, status = status }
