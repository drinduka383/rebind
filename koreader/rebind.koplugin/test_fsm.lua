-- Standalone unit tests for koreader/rebind.koplugin/fsm.lua (zero KOReader dependency).
package.path = "./koreader/rebind.koplugin/?.lua;" .. package.path
local fsm = require("fsm")

local function assert_eq(actual, expected, msg)
    if actual ~= expected then
        error(string.format("%s: expected '%s', got '%s'", msg or "assert_eq", tostring(expected), tostring(actual)))
    end
end

-- 1. Pure path helper checks
assert_eq(
    fsm.hidden_backup_path("/mnt/onboard/On Growth and Form.epub"),
    "/mnt/onboard/.rebind-backups/On Growth and Form.epub",
    "hidden backup path"
)
assert_eq(
    fsm.make_kepub_sibling_path("/mnt/onboard/On Growth and Form.epub"),
    "/mnt/onboard/On Growth and Form.rebind.kepub.epub",
    "kepub sibling from .epub"
)
assert_eq(
    fsm.make_kepub_sibling_path("/mnt/onboard/Book.rebind.kepub.epub"),
    "/mnt/onboard/Book.rebind.kepub.epub",
    "kepub sibling does not double-append .rebind"
)

-- 2. KOReader happy path (epub3): idle -> probing -> analyzing -> checklist -> applying -> swap -> done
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

s, eff, err = fsm.transition(s, { kind = fsm.EVENTS.ANALYSIS_OK, report = {}, policy = { target_format = "epub3" } })
assert_eq(err, nil, "analysis ok err")
assert_eq(s.kind, fsm.STATES.SHOWING_CHECKLIST, "checklist state")

s, eff, err = fsm.transition(s, { kind = fsm.EVENTS.APPLY_FIX })
assert_eq(err, nil, "apply fix err")
assert_eq(s.kind, fsm.STATES.APPLYING_FIX, "applying state")

s, eff, err = fsm.transition(s, { kind = fsm.EVENTS.FIX_OK, tmp_output_path = "/tmp/fixed.epub" })
assert_eq(err, nil, "fix ok err")
assert_eq(s.kind, fsm.STATES.ATOMIC_SWAP_RELOAD, "swap state")
assert_eq(eff[1].kind, "atomic_swap_and_reload", "swap effect")
assert_eq(eff[1].backup_path, "/mnt/onboard/.rebind-backups/book.epub", "hidden backup path")

s, eff, err = fsm.transition(s, { kind = fsm.EVENTS.SWAP_OK })
assert_eq(err, nil, "swap ok err")
assert_eq(s.kind, fsm.STATES.DONE, "done state")
assert_eq(eff[1].output_mode, "in_place_reload", "epub3 output mode")

-- 3. Stock Kobo happy path (kepub): checklist -> applying -> exporting_kepub -> done
local ks = {
    kind = fsm.STATES.SHOWING_CHECKLIST,
    book_path = "/mnt/onboard/Quran.epub",
    backend = { mode = "remote", target = "http://pi:8080" },
    report = {},
    policy = { target_format = "kepub", kepub_font_scale = { custom_percent = 170 } },
}
ks, eff, err = fsm.transition(ks, { kind = fsm.EVENTS.APPLY_FIX })
assert_eq(err, nil, "kepub apply err")
assert_eq(ks.kind, fsm.STATES.APPLYING_FIX, "kepub applying state")

ks, eff, err = fsm.transition(ks, { kind = fsm.EVENTS.FIX_OK, tmp_output_path = "/tmp/fixed.kepub.epub" })
assert_eq(err, nil, "kepub fix ok err")
assert_eq(ks.kind, fsm.STATES.EXPORTING_KEPUB, "exporting kepub state")
assert_eq(eff[1].kind, "export_kepub_and_archive_original", "export kepub effect")
assert_eq(eff[1].output_path, "/mnt/onboard/Quran.rebind.kepub.epub", "kepub output path")
assert_eq(eff[1].backup_path, "/mnt/onboard/.rebind-backups/Quran.epub", "kepub backup path")

ks, eff, err = fsm.transition(ks, { kind = fsm.EVENTS.SWAP_OK })
assert_eq(err, nil, "kepub swap ok err")
assert_eq(ks.kind, fsm.STATES.DONE, "kepub done state")
assert_eq(eff[1].output_mode, "export_kepub", "kepub output mode")

-- 4. Swap/export failure MUST trigger rollback_backup before entering failed
local fail_s = {
    kind = fsm.STATES.EXPORTING_KEPUB,
    book_path = "/mnt/onboard/a.epub",
    output_path = "/mnt/onboard/a.rebind.kepub.epub",
    backup_path = "/mnt/onboard/.rebind-backups/a.epub",
}
fail_s, eff, err = fsm.transition(fail_s, { kind = fsm.EVENTS.SWAP_ERR, error = "disk full" })
assert_eq(err, nil, "swap err transition")
assert_eq(fail_s.kind, fsm.STATES.ROLLBACK_BACKUP, "rollback state")
assert_eq(eff[1].kind, "rollback_backup", "rollback effect")
assert_eq(eff[1].output_path, "/mnt/onboard/a.rebind.kepub.epub", "rollback cleans partial output")

fail_s, eff, err = fsm.transition(fail_s, { kind = fsm.EVENTS.ROLLBACK_DONE })
assert_eq(err, nil, "rollback done")
assert_eq(fail_s.kind, fsm.STATES.FAILED, "failed after rollback")

-- 5. Illegal transition rejected explicitly
local bad_next, _, bad_err = fsm.transition(fsm.initial(), { kind = fsm.EVENTS.APPLY_FIX })
assert_eq(bad_next, nil, "illegal transition returns nil state")
assert(bad_err ~= nil, "illegal transition returns explicit error")

print("ALL KOREADER FSM TESTS PASSED")
