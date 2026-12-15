-- Run from apps/rex/script: lua tests/test_rex.lua
-- Loads rex.lua with a stub `bricolo`, then tests its pure helpers.
local log = {}
bricolo = {
  timer = { every = function() return 1 end },
  hotkey = { bind = function() return "h1" end },
  log = { info = function(m) log[#log + 1] = m end, warn = function(m) log[#log + 1] = m end },
}
local m = dofile("rex.lua")
local failures = 0
local function eq(got, want, name)
  if got ~= want then
    failures = failures + 1
    print("FAIL " .. name .. ": got " .. tostring(got) .. ", want " .. tostring(want))
  end
end

local panes = m.parse_status("blocked\tpermission\tb1\tweb\tFix login\nworking\t\tb2\tapi\t\n\n")
eq(#panes, 2, "two panes")
eq(panes[1].kind, "permission", "kind")
eq(panes[2].kind, "", "empty kind keeps its place")
eq(panes[2].block, "b2", "block after an empty field")

local function events(prev, list)
  local out = {}
  for _, c in ipairs(m.changes(prev, list)) do out[#out + 1] = c.pane.block .. "=" .. c.event end
  return table.concat(out, ",")
end
local function p(block, state) return { block = block, state = state, kind = "", session = "", title = "" } end
eq(events({ b1 = "working" }, { p("b1", "blocked") }), "b1=blocked", "working to blocked")
eq(events({ b1 = "blocked" }, { p("b1", "blocked") }), "", "still blocked: no repeat")
eq(events({ b1 = "working" }, { p("b1", "done") }), "b1=done", "working to done")
eq(events({ b1 = "idle" }, { p("b1", "done") }), "", "idle to done: quiet")
eq(events({}, { p("b9", "blocked") }), "b9=blocked", "new pane already blocked")
eq(events({}, { p("b9", "working") }), "", "new pane working: quiet")
eq(events({ b1 = "working" }, { p("b1", "error") }), "b1=error", "error")

local title, body, spoken = m.message({ block = "b1", state = "blocked", kind = "question", session = "web", title = "Fix login" }, "blocked")
eq(title, "Agent has a question", "blocked title")
eq(body, "web · Fix login", "body")
eq(spoken, "An agent in web has a question", "spoken")
local _, _, quiet = m.message(p("b1", "done"), "done")
eq(quiet, nil, "done is silent")

print(failures == 0 and "OK" or (failures .. " failed"))
os.exit(failures == 0 and 0 or 1)
