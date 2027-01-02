-- Explicit, zero-I/O Finite State Machine for KOReader Rebind plugin.
-- Pure transition function: fsm.transition(state, event) -> next_state, effects, err
-- Supports BOTH reading modes explicitly:
--   * "epub3" (KOReader / universal): in-place replace + reload, original archived in .rebind-backups/
--   * "kepub" (Stock Kobo / Nickel): sibling .rebind.kepub.epub export, original archived in .rebind-backups/

local M = {}

M.STATES = {
    IDLE = "idle",
    PROBING_BACKEND = "probing_backend",
    ANALYZING_BOOK = "analyzing_book",
    SHOWING_CHECKLIST = "showing_checklist",
    APPLYING_FIX = "applying_fix",
    ATOMIC_SWAP_RELOAD = "atomic_swap_reload",
    EXPORTING_KEPUB = "exporting_kepub",
    DONE = "done",
    ROLLBACK_BACKUP = "rollback_backup",
    FAILED = "failed",
}

M.EVENTS = {
    START = "start",
    BACKEND_READY = "backend_ready",
    BACKEND_UNAVAILABLE = "backend_unavailable",
    ANALYSIS_OK = "analysis_ok",
    ANALYSIS_ERR = "analysis_err",
    UPDATE_POLICY = "update_policy",
    APPLY_FIX = "apply_fix",
    CANCEL = "cancel",
    FIX_OK = "fix_ok",
    FIX_ERR = "fix_err",
    SWAP_OK = "swap_ok",
    SWAP_ERR = "swap_err",
    ROLLBACK_DONE = "rollback_done",
    RESET = "reset",
}

function M.initial()
    return { kind = M.STATES.IDLE }
end

local function copy_table(t)
    local out = {}
    for k, v in pairs(t) do
        out[k] = v
    end
    return out
end

local function split_dir_and_name(path)
    local dir, name = path:match("^(.*)/([^/]+)$")
    if dir and name then
        return dir, name
    end
    return ".", path
end

--- Hidden backup path inside `.rebind-backups/` so neither Stock Kobo nor KOReader
--- indexes the backup as a duplicate library book.
function M.hidden_backup_path(book_path)
    local dir, name = split_dir_and_name(book_path)
    if dir == "" then
        return "/.rebind-backups/" .. name
    end
    return dir .. "/.rebind-backups/" .. name
end

--- Sibling `.rebind.kepub.epub` output path for Stock Kobo mode.
function M.make_kepub_sibling_path(book_path)
    local dir, name = split_dir_and_name(book_path)
    local stem = name
        :gsub("%.[Rr][Ee][Bb][Ii][Nn][Dd]%.[Kk][Ee][Pp][Uu][Bb]%.[Ee][Pp][Uu][Bb]$", "")
        :gsub("%.[Kk][Ee][Pp][Uu][Bb]%.[Ee][Pp][Uu][Bb]$", "")
        :gsub("%.[Rr][Ee][Bb][Ii][Nn][Dd]%.[Ee][Pp][Uu][Bb]$", "")
        :gsub("%.[Ee][Pp][Uu][Bb]$", "")
    local out_name = stem .. ".rebind.kepub.epub"
    if dir == "" then
        return "/" .. out_name
    end
    return dir .. "/" .. out_name
end

--- Pure exhaustive transition function.
--- @param state table Current tagged state `{ kind = M.STATES.* , ... }`
--- @param event table Tagged event `{ kind = M.EVENTS.*, ... }`
--- @return table|nil next_state
--- @return table|nil effects
--- @return string|nil err
function M.transition(state, event)
    local s = state.kind
    local e = event.kind

    if (s == M.STATES.IDLE or s == M.STATES.DONE or s == M.STATES.FAILED) and e == M.EVENTS.START then
        if not event.book_path then
            return nil, nil, "start event requires book_path"
        end
        return {
            kind = M.STATES.PROBING_BACKEND,
            book_path = event.book_path,
        }, {
            { kind = "probe_backend" },
        }, nil
    end

    if s == M.STATES.PROBING_BACKEND and e == M.EVENTS.BACKEND_READY then
        return {
            kind = M.STATES.ANALYZING_BOOK,
            book_path = state.book_path,
            backend = event.backend, -- { mode = "local"|"remote", target = path_or_url }
        }, {
            { kind = "analyze_book", book_path = state.book_path, backend = event.backend },
        }, nil
    end

    if s == M.STATES.PROBING_BACKEND and e == M.EVENTS.BACKEND_UNAVAILABLE then
        return {
            kind = M.STATES.FAILED,
            error = event.error or "No local ARM binary or configured Pi server available.",
        }, {
            { kind = "show_error", message = event.error or "Backend unavailable." },
        }, nil
    end

    if s == M.STATES.ANALYZING_BOOK and e == M.EVENTS.ANALYSIS_OK then
        return {
            kind = M.STATES.SHOWING_CHECKLIST,
            book_path = state.book_path,
            backend = state.backend,
            report = event.report,
            policy = event.policy,
        }, {
            { kind = "render_checklist", report = event.report, policy = event.policy },
        }, nil
    end

    if s == M.STATES.ANALYZING_BOOK and e == M.EVENTS.ANALYSIS_ERR then
        return {
            kind = M.STATES.FAILED,
            error = event.error or "Analysis failed.",
        }, {
            { kind = "show_error", message = event.error or "Analysis failed." },
        }, nil
    end

    if s == M.STATES.SHOWING_CHECKLIST and e == M.EVENTS.UPDATE_POLICY then
        local next_state = copy_table(state)
        next_state.policy = event.policy
        return next_state, {
            { kind = "render_checklist", report = state.report, policy = event.policy },
        }, nil
    end

    if s == M.STATES.SHOWING_CHECKLIST and e == M.EVENTS.CANCEL then
        return { kind = M.STATES.IDLE }, {}, nil
    end

    if s == M.STATES.SHOWING_CHECKLIST and e == M.EVENTS.APPLY_FIX then
        return {
            kind = M.STATES.APPLYING_FIX,
            book_path = state.book_path,
            backend = state.backend,
            report = state.report,
            policy = state.policy,
        }, {
            {
                kind = "run_fix",
                book_path = state.book_path,
                backend = state.backend,
                policy = state.policy,
            },
        }, nil
    end

    if s == M.STATES.APPLYING_FIX and e == M.EVENTS.FIX_OK then
        local backup_path = M.hidden_backup_path(state.book_path)
        local target_format = (state.policy and state.policy.target_format) or "epub3"

        if target_format == "kepub" then
            local output_path = M.make_kepub_sibling_path(state.book_path)
            return {
                kind = M.STATES.EXPORTING_KEPUB,
                book_path = state.book_path,
                output_path = output_path,
                tmp_output_path = event.tmp_output_path,
                backup_path = backup_path,
                metrics = event.metrics,
            }, {
                {
                    kind = "export_kepub_and_archive_original",
                    book_path = state.book_path,
                    output_path = output_path,
                    tmp_output_path = event.tmp_output_path,
                    backup_path = backup_path,
                },
            }, nil
        end

        return {
            kind = M.STATES.ATOMIC_SWAP_RELOAD,
            book_path = state.book_path,
            output_path = state.book_path,
            tmp_output_path = event.tmp_output_path,
            backup_path = backup_path,
            metrics = event.metrics,
        }, {
            {
                kind = "atomic_swap_and_reload",
                book_path = state.book_path,
                tmp_output_path = event.tmp_output_path,
                backup_path = backup_path,
            },
        }, nil
    end

    if s == M.STATES.APPLYING_FIX and e == M.EVENTS.FIX_ERR then
        return {
            kind = M.STATES.FAILED,
            error = event.error or "Fix failed.",
        }, {
            { kind = "show_error", message = event.error or "Fix failed." },
        }, nil
    end

    if s == M.STATES.ATOMIC_SWAP_RELOAD and e == M.EVENTS.SWAP_OK then
        return {
            kind = M.STATES.DONE,
            output_mode = "in_place_reload",
            book_path = state.book_path,
            output_path = state.output_path,
            backup_path = state.backup_path,
            metrics = state.metrics,
        }, {
            {
                kind = "show_done",
                output_mode = "in_place_reload",
                output_path = state.output_path,
                backup_path = state.backup_path,
                metrics = state.metrics,
            },
        }, nil
    end

    if s == M.STATES.EXPORTING_KEPUB and e == M.EVENTS.SWAP_OK then
        return {
            kind = M.STATES.DONE,
            output_mode = "export_kepub",
            book_path = state.book_path,
            output_path = state.output_path,
            backup_path = state.backup_path,
            metrics = state.metrics,
        }, {
            {
                kind = "show_done",
                output_mode = "export_kepub",
                output_path = state.output_path,
                backup_path = state.backup_path,
                metrics = state.metrics,
            },
        }, nil
    end

    if (s == M.STATES.ATOMIC_SWAP_RELOAD or s == M.STATES.EXPORTING_KEPUB) and e == M.EVENTS.SWAP_ERR then
        return {
            kind = M.STATES.ROLLBACK_BACKUP,
            book_path = state.book_path,
            output_path = state.output_path,
            backup_path = state.backup_path,
            error = event.error or "Swap or export failed.",
        }, {
            {
                kind = "rollback_backup",
                book_path = state.book_path,
                output_path = state.output_path,
                backup_path = state.backup_path,
                error = event.error or "Swap or export failed.",
            },
        }, nil
    end

    if s == M.STATES.ROLLBACK_BACKUP and e == M.EVENTS.ROLLBACK_DONE then
        return {
            kind = M.STATES.FAILED,
            error = state.error .. " (Original file restored from backup.)",
        }, {
            { kind = "show_error", message = state.error .. " Original book restored." },
        }, nil
    end

    if e == M.EVENTS.RESET then
        return { kind = M.STATES.IDLE }, {}, nil
    end

    return nil, nil, string.format("invalid transition: event '%s' not allowed in state '%s'", tostring(e), tostring(s))
end

return M
