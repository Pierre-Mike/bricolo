-- Run from apps/sound-mixer/script: lua tests/test_sound_mixer.lua
-- Loads sound_mixer.lua with a stub `bricolo` and a fake sidecar.
local answer = "granted\ncom.a\t40\t0\tApp A\t\nname:b\t100\t1\tb\tthe tap stopped\n"
local sent, tile, widget, warnings, tick, opened, during = {}, nil, nil, 0, nil, nil, nil
bricolo = {
  timer = { every = function(_, fn) tick = fn end },
  log = { warn = function() warnings = warnings + 1 end },
  app = { open_url = function(url) opened = url return true end },
  ui = {
    set_tile = function(t) tile = t return true end,
    set_widget = function(w) widget = w return true end,
    clear_widget = function() widget = nil return true end,
  },
  http = {
    request = function(r)
      sent[#sent + 1] = r.method .. " " .. r.url:match("//[^/]+(.*)") .. " " .. (r.body or "")
      -- What happens while this request is under way.
      if during then
        local f = during
        during = nil
        f()
      end
      if not answer then return nil, "timeout" end
      return { status = 200, headers = {}, body = answer }
    end,
  },
}
local m = dofile("sound_mixer.lua")
local failures = 0
local function eq(got, want, name)
  if got ~= want then
    failures = failures + 1
    print("FAIL " .. name .. ": got " .. tostring(got) .. ", want " .. tostring(want))
  end
end

eq(sent[1], "GET /apps?format=lines ", "asks once at start")
local a, b = widget.sliders[1], widget.sliders[2]
eq(a.id .. " " .. a.label .. " " .. a.value .. " " .. tostring(a.muted), "com.a App A 40 false", "a slider")
eq(a.note, nil, "nothing wrong with it")
eq(tostring(b.muted) .. " " .. b.note, "true At normal volume: the tap stopped", "a muted app with an error")
eq(#widget.rows, 0, "sliders only")
eq(#tile.buttons, 1, "no settings button")
eq(tile.status, "2 apps playing", "status")
eq(tile.switches[1].on, false, "not all are muted")

tile = nil
tick()
eq(tile, nil, "nothing changed: nothing drawn")

answer = "granted\nname:b\t100\t1\tb\t\n"
tick()
eq(tile.switches[1].on, true, "all are muted")
tile.on_switch("mute", false)
eq(sent[#sent - 1], 'POST /mute {"muted": false}', "unmutes")
eq(sent[#sent], "GET /apps?format=lines ", "then reads again")
tile.on_button("reset")
eq(sent[#sent - 1], "POST /reset {}", "resets")

-- A drag: two moves arrive while the first is being sent.
local before = #sent
widget.on_slider("x\"y", 50, false)
eq(sent[before + 1], 'POST /apps {"id": "x\\u0022y", "volume": 50, "muted": false}', "sets one app, its id quoted")
before = #sent
local move = widget.on_slider
during = function()
  move("com.a", 20, false)
  move("com.a", 30, true)
end
move("com.a", 10, false)
eq(sent[before + 2], 'POST /apps {"id": "com.a", "volume": 30, "muted": true}', "skips to the newest move")
eq(sent[before + 3], "GET /apps?format=lines ", "then reads once")
eq(#sent, before + 3, "nothing else")

-- A move while the poll is under way: its answer is from before the move.
widget = nil
answer = "granted\ncom.a\t90\t0\tApp A\t\n"
during = function()
  move("com.a", 60, false)
end
tick()
eq(widget, nil, "a stale answer is not drawn")
answer = "granted\ncom.a\t60\t0\tApp A\t\n"
tick()
eq(widget.sliders[1].value, 60, "the next one is")

answer = nil
tick()
tick()
eq(warnings, 1, "one warning while the sidecar is down")
eq(widget, nil, "no stale volumes")
answer = "waiting\n"
tick()
eq(widget.rows[1].label, "No app is playing sound", "empty list")
eq(tile.status:match("System Audio Recording"), "System Audio Recording", "the permission")
tile.on_button("settings")
eq(opened:match("^x%-apple%.systempreferences:"), "x-apple.systempreferences:", "opens the settings")

local many = { capture = "granted", apps = {} }
for i = 1, 20 do many.apps[i] = { id = "x" .. i, name = "x" .. i, volume = 100, muted = false, error = "" } end
eq(#m.sliders(many), 16, "a widget holds 16 sliders")
eq(m.rows(many)[1].label, "and 4 more", "the rest is counted")

print(failures == 0 and "OK" or (failures .. " failed"))
os.exit(failures == 0 and 0 or 1)
