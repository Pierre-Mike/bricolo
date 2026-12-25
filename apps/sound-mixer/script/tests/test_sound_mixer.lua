-- Run from apps/sound-mixer/script: lua tests/test_sound_mixer.lua
-- Loads sound_mixer.lua with a stub `bricolo` and a fake sidecar.
local answer = "granted\ncom.a\t40\t0\tApp A\nname:b\t100\t1\tb\n"
local sent, tile, widget, warnings, tick = {}, nil, nil, 0, nil
bricolo = {
  timer = { every = function(_, fn) tick = fn end },
  log = { warn = function() warnings = warnings + 1 end },
  ui = {
    set_tile = function(t) tile = t return true end,
    set_widget = function(w) widget = w return true end,
    clear_widget = function() widget = nil return true end,
  },
  http = {
    request = function(r)
      sent[#sent + 1] = r.method .. " " .. r.url:match("//[^/]+(.*)") .. " " .. (r.body or "")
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
eq(widget.rows[1].label .. "=" .. widget.rows[1].value, "App A=40%", "a volume")
eq(widget.rows[2].value, "muted", "a muted app")
eq(tile.status, "2 apps playing", "status")
eq(tile.switches[1].on, false, "not all are muted")

tile = nil
tick()
eq(tile, nil, "nothing changed: nothing drawn")

answer = "granted\nname:b\t100\t1\tb\n"
tick()
eq(tile.switches[1].on, true, "all are muted")
tile.on_switch("mute", false)
eq(sent[#sent - 1], 'POST /mute {"muted": false}', "unmutes")
eq(sent[#sent], "GET /apps?format=lines ", "then reads again")
tile.on_button("reset")
eq(sent[#sent - 1], "POST /reset {}", "resets")

answer = nil
tick()
tick()
eq(warnings, 1, "one warning while the sidecar is down")
eq(widget, nil, "no stale volumes")
answer = "waiting\n"
tick()
eq(widget.rows[1].label, "No app is playing sound", "empty list")
eq(tile.status, "no sound arrives: check System Audio Recording", "the permission")

local many = { capture = "granted", apps = {} }
for i = 1, 20 do many.apps[i] = { id = "x" .. i, name = "x" .. i, volume = 100, muted = false } end
local rows = m.rows(many)
eq(#rows, 16, "a widget holds 16 rows")
eq(rows[16].label, "and 5 more", "the rest is counted")

print(failures == 0 and "OK" or (failures .. " failed"))
os.exit(failures == 0 and 0 or 1)
