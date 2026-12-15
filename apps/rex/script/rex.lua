-- rex.lua: tells me when an agent in Rex needs me, and jumps to it.
--
-- Every 3 s it asks the rex sidecar (port 8800) for the state each agent
-- reported to Rex. When one turns blocked it shows a notification and says it
-- out loud; when one finishes or fails it shows a notification.
-- ctrl+alt+cmd+j focuses the agent that most recently needed me and brings Rex
-- to the front.

local BASE = "http://127.0.0.1:8800"
local POLL_MS = 3000
local CHORD = "ctrl+alt+cmd+j"
local REX_APP = "com.superlogical.rex"
local SPEAK = true -- say "an agent needs you" out loud when one is blocked

-- ---------- pure helpers: no bricolo calls ----------

local function split(line, sep)
  local fields, start = {}, 1
  while true do
    local at = string.find(line, sep, start, true)
    if not at then
      fields[#fields + 1] = string.sub(line, start)
      return fields
    end
    fields[#fields + 1] = string.sub(line, start, at - 1)
    start = at + #sep
  end
end

-- One pane per line: state, kind, block, session label, title.
local function parse_status(body)
  local panes = {}
  for line in string.gmatch(body or "", "[^\n]+") do
    local f = split(line, "\t")
    if f[3] and f[3] ~= "" then
      panes[#panes + 1] = { state = f[1], kind = f[2], block = f[3], session = f[4] or "", title = f[5] or "" }
    end
  end
  return panes
end

-- What changed since the last poll. Returns {pane, event} pairs, where event is
-- "blocked", "error" or "done". A pane seen for the first time alerts only if
-- it is blocked. `previous` maps block id to state.
local function changes(previous, panes)
  local events = {}
  for _, pane in ipairs(panes) do
    local before = previous[pane.block]
    if pane.state ~= before then
      if pane.state == "blocked" or pane.state == "error" then
        events[#events + 1] = { pane = pane, event = pane.state }
      elseif pane.state == "done" and before == "working" then
        events[#events + 1] = { pane = pane, event = "done" }
      end
    end
  end
  return events
end

local REASONS = {
  permission = "wants your permission",
  question = "has a question",
  auth = "needs a password",
}

local function where(pane)
  if pane.title ~= "" and pane.session ~= "" then
    return pane.session .. " · " .. pane.title
  end
  return pane.title ~= "" and pane.title or pane.session
end

-- Notification title, body and the line to say out loud (nil: stay quiet).
local function message(pane, event)
  if event == "blocked" then
    local reason = REASONS[pane.kind] or "is waiting for you"
    return "Agent " .. reason, where(pane), "An agent in " .. (pane.session ~= "" and pane.session or "Rex") .. " " .. reason
  elseif event == "error" then
    return "Agent hit an error", where(pane), nil
  end
  return "Agent finished", where(pane), nil
end

-- ---------- bricolo calls ----------

local previous = nil -- nil until the first poll, which only records states
local last_alert = nil -- block id of the agent that most recently needed me
local blocked_now = {}
local busy = false
local sidecar_ok = true

local function call(method, path, body)
  local response, err = bricolo.http.request({
    url = BASE .. path,
    method = method,
    headers = { ["x-bricolo"] = "1", ["content-type"] = "text/plain; charset=utf-8" },
    body = body or "",
    timeout_ms = 10000,
  })
  if not response then
    return nil, "cannot reach the rex sidecar: " .. err
  end
  if response.status >= 400 then
    return nil, "rex sidecar " .. response.status .. ": " .. response.body
  end
  return response.body
end

local function alert(pane, event)
  local title, body, spoken = message(pane, event)
  local ok, err = bricolo.notify.show(title, body)
  if not ok then
    bricolo.log.warn("cannot notify: " .. err)
  end
  if SPEAK and spoken then
    local said, serr = bricolo.tts.speak(spoken)
    if not said then
      bricolo.log.warn("cannot speak: " .. serr)
    end
  end
  bricolo.log.info(event .. ": " .. pane.block .. " " .. body)
end

local function poll()
  if busy then
    return
  end
  busy = true
  local body, err = call("GET", "/status?format=lines")
  busy = false
  if not body then
    if sidecar_ok then
      bricolo.log.warn(err)
    end
    sidecar_ok = false
    return
  end
  if not sidecar_ok then
    bricolo.log.info("rex sidecar answers again")
  end
  sidecar_ok = true

  local panes = parse_status(body)
  if previous then
    for _, change in ipairs(changes(previous, panes)) do
      if change.event == "blocked" then
        last_alert = change.pane.block
      end
      alert(change.pane, change.event)
    end
  end
  previous, blocked_now = {}, {}
  for _, pane in ipairs(panes) do
    previous[pane.block] = pane.state
    if pane.state == "blocked" then
      blocked_now[#blocked_now + 1] = pane.block
    end
  end
end

-- The agent that most recently needed me if it still waits, else any waiting one.
local function jump()
  local target = nil
  for _, block in ipairs(blocked_now) do
    if block == last_alert then
      target = block
    end
  end
  target = target or blocked_now[1] or last_alert
  if not target then
    bricolo.notify.show("No agent is waiting", "Nothing in Rex needs you right now")
    return
  end
  local _, err = call("POST", "/focus?block=" .. target)
  if err then
    bricolo.log.warn("cannot focus " .. target .. ": " .. err)
    return
  end
  local ok, aerr = bricolo.app.launch(REX_APP)
  if not ok then
    bricolo.log.warn("cannot bring Rex to the front: " .. aerr)
  end
end

local timer = bricolo.timer.every(POLL_MS, poll)
local id, err = bricolo.hotkey.bind(CHORD, jump)
if not id then
  bricolo.log.warn("cannot bind " .. CHORD .. ": " .. err)
end
bricolo.log.info("rex ready: polling every " .. POLL_MS .. " ms, " .. CHORD .. " jumps to a waiting agent")

-- Exposed for tests run outside the node.
return { parse_status = parse_status, changes = changes, message = message, timer = timer }
