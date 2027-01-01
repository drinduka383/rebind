-- Standalone unit tests for koreader/rebind.koplugin/fsm.lua (zero KOReader dependency).
package.path = "./koreader/rebind.koplugin/?.lua;" .. package.path
local fsm = require("fsm")

local function assert_eq(actual, expected, msg)
    if actual ~= expected then
        error(string.format("%s: expected '%s', got '%s'", msg or "assert_eq", tostring(expected), tostring(actual)))
    end
end

-- 1. Happy path: idle -> probing -> analyzing -> checklist -> applying -> swap -> done
local s = fsm.initial()
assert_eq(s.kind, fsm.STATES.IDLE, "initial state")

local eff, err
s, eff, err = fsm.transition(s, { kind = fsm.EVENTS.START, book_path = "/mnt/onboard/book.epub" })
assert_eq(err, nil, "start err")
assert_eq(s.kind, fsm.STATES.PROBING_BACKEND, "probing state")
assert_eq(eff[1].kind, "probe_backend", "probe effect")

s, eff, err = fsm.transition(s, { kind = fsm.EVENTS.BACKEND_READY, backend = { mode = "local", target = "/bin/rebind" } })
assert_eq(err, nil, "backend ready err")
assert_eq(s.kind, fsm.STATES.ANALYZING_BOOK, "analyzing state")

s, eff, err = fsm.transition(s, { kind = fsm.EVENTS.ANALYSIS_OK, report = {}, policy = {} })
assert_eq(err, nil, "analysis ok err")
assert_eq(s.kind, fsm.STATES.SHOWING_CHECKLIST, "checklist state")

s, eff, err = fsm.transition(s, { kind = fsm.EVENTS.APPLY_FIX })
assert_eq(err, nil, "apply fix err")
assert_eq(s.kind, fsm.STATES.APPLYING_FIX, "applying state")

s, eff, err = fsm.transition(s, { kind = fsm.EVENTS.FIX_OK, tmp_output_path = "/tmp/fixed.epub" })
assert_eq(err, nil, "fix ok err")
assert_eq(s.kind, fsm.STATES.ATOMIC_SWAP_RELOAD, "swap state")
assert_eq(eff[1].backup_path, "/mnt/onboard/book.epub.orig.epub", "mandatory backup path")

s, eff, err = fsm.transition(s, { kind = fsm.EVENTS.SWAP_OK })
assert_eq(err, nil, "swap ok err")
assert_eq(s.kind, fsm.STATES.DONE, "done state")

-- 2. Swap failure MUST trigger rollback_backup before entering failed
local fail_s = { kind = fsm.STATES.ATOMIC_SWAP_RELOAD, book_path = "/a.epub", backup_path = "/a.epub.orig.epub" }
fail_s, eff, err = fsm.transition(fail_s, { kind = fsm.EVENTS.SWAP_ERR, error = "disk full" })
assert_eq(err, nil, "swap err transition")
assert_eq(fail_s.kind, fsm.STATES.ROLLBACK_BACKUP, "rollback state")
assert_eq(eff[1].kind, "rollback_backup", "rollback effect")

fail_s, eff, err = fsm.transition(fail_s, { kind = fsm.EVENTS.ROLLBACK_DONE })
assert_eq(err, nil, "rollback done")
assert_eq(fail_s.kind, fsm.STATES.FAILED, "failed after rollback")

-- 3. Illegal transition rejected explicitly
local bad_next, _, bad_err = fsm.transition(fsm.initial(), { kind = fsm.EVENTS.APPLY_FIX })
assert_eq(bad_next, nil, "illegal transition returns nil state")
assert(bad_err ~= nil, "illegal transition returns explicit error")

print("ALL KOREADER FSM TESTS PASSED")
