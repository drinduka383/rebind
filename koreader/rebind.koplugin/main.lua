-- KOReader plugin shell for Rebind.
-- Supports BOTH KOReader readers (in-place EPUB 3 + reload) and Stock Kobo readers
-- (KePub export with font scaling + hidden `.rebind-backups/` archival).
-- All control flow executes strictly through `fsm.lua` (zero implicit state flags).

local ButtonDialog = require("ui/widget/buttondialog")
local DataStorage = require("datastorage")
local Dispatcher = require("dispatcher")
local Event = require("ui/event")
local InfoMessage = require("ui/widget/infomessage")
local InputDialog = require("ui/widget/inputdialog")
local JSON = require("json")
local UIManager = require("ui/uimanager")
local WidgetContainer = require("ui/widget/container/widgetcontainer")
local http = require("socket.http")
local lfs = require("libs/libkoreader-lfs")
local ltn12 = require("ltn12")
local socket = require("socket")
local socketutil = require("socketutil")
local _ = require("gettext")

local fsm = require("fsm")

local RebindPlugin = WidgetContainer:extend{
    name = "rebind",
    is_doc_only = false,
}

local SCALE_PRESETS = {
    { key = "native", label = "1.0x (Native KePub)", value = "native" },
    { key = "match_epub", label = "1.5x (Match EPUB)", value = "match_epub" },
    { key = "170", label = "1.7x (Larger)", value = { custom_percent = 170 } },
    { key = "130", label = "1.3x (Slightly larger)", value = { custom_percent = 130 } },
}

local function scale_key(scale)
    if scale == "match_epub" then
        return "match_epub"
    end
    if type(scale) == "table" and scale.custom_percent then
        return tostring(scale.custom_percent)
    end
    return "native"
end

local function scale_label(scale)
    local k = scale_key(scale)
    for _, preset in ipairs(SCALE_PRESETS) do
        if preset.key == k then
            return preset.label
        end
    end
    return k .. "%"
end

local function next_scale(scale)
    local k = scale_key(scale)
    for i, preset in ipairs(SCALE_PRESETS) do
        if preset.key == k then
            local nxt = SCALE_PRESETS[(i % #SCALE_PRESETS) + 1]
            return nxt.value
        end
    end
    return SCALE_PRESETS[2].value
end

local function parent_dir(path)
    return path:match("^(.*)/[^/]+$") or "."
end

local function basename(path)
    return path:match("([^/]+)$") or path
end

local function read_all_bytes(path)
    local f, err = io.open(path, "rb")
    if not f then
        return nil, err
    end
    local data = f:read("*a")
    f:close()
    return data, nil
end

local function http_post_raw(target_url, payload, content_type, out_file_path)
    local resp_chunks = {}
    local sink
    local out_f
    if out_file_path then
        local f_err
        out_f, f_err = io.open(out_file_path, "wb")
        if not out_f then
            return nil, nil, tostring(f_err)
        end
        sink = ltn12.sink.file(out_f)
    else
        sink = ltn12.sink.table(resp_chunks)
    end

    socketutil:set_timeout(socketutil.FILE_BLOCK_TIMEOUT, socketutil.FILE_TOTAL_TIMEOUT)
    local code, resp_headers, status = socket.skip(1, http.request({
        url = target_url,
        method = "POST",
        source = ltn12.source.string(payload),
        headers = {
            ["Content-Type"] = content_type,
            ["Content-Length"] = tostring(#payload),
            ["Accept-Encoding"] = "identity",
        },
        sink = sink,
    }))
    socketutil:reset_timeout()

    if resp_headers == nil then
        if out_file_path then
            os.remove(out_file_path)
        end
        return nil, nil, tostring(code or status or "network request failed")
    end

    local num_code = tonumber(code) or 0
    if num_code < 200 or num_code >= 300 then
        if out_file_path then
            os.remove(out_file_path)
        end
        return num_code, nil, tostring(status or ("HTTP " .. tostring(code)))
    end

    if out_file_path then
        return num_code, true, nil
    end
    return num_code, table.concat(resp_chunks), nil
end

local function build_multipart(boundary, filename, file_bytes, policy_json)
    local parts = {
        "--" .. boundary .. "\r\n",
        'Content-Disposition: form-data; name="policy"\r\n\r\n',
        policy_json,
        "\r\n",
        "--" .. boundary .. "\r\n",
        string.format(
            'Content-Disposition: form-data; name="file"; filename="%s"\r\n',
            filename:gsub('["\r\n]', "_")
        ),
        "Content-Type: application/epub+zip\r\n\r\n",
        file_bytes,
        "\r\n--" .. boundary .. "--\r\n",
    }
    return table.concat(parts)
end

local function move_file(src, dst)
    local ok, err = os.rename(src, dst)
    if ok then
        return true, nil
    end
    -- Fallback for cross-filesystem moves (e.g. Android/Linux separate cache mount).
    local inp, in_err = io.open(src, "rb")
    if not inp then
        return false, in_err or err
    end
    local out, out_err = io.open(dst, "wb")
    if not out then
        inp:close()
        return false, out_err or err
    end
    while true do
        local chunk = inp:read(65536)
        if not chunk then
            break
        end
        local w_ok, w_err = out:write(chunk)
        if not w_ok then
            inp:close()
            out:close()
            os.remove(dst)
            return false, w_err
        end
    end
    inp:close()
    out:close()
    os.remove(src)
    return true, nil
end

function RebindPlugin:init()
    self.state = fsm.initial()
    self.settings_path = DataStorage:getSettingsDir() .. "/rebind.json"
    self.config = self:loadConfig()

    self.ui.menu:registerToMainMenu(self)
    Dispatcher:registerAction("rebind_inspect_current", {
        category = "none",
        event = "RebindInspectCurrent",
        title = _("Rebind: Inspect & Fix Current EPUB"),
        general = true,
    })
end

function RebindPlugin:onRebindInspectCurrent()
    local doc_path = self.ui and self.ui.document and self.ui.document.file
    if not doc_path or not doc_path:lower():match("%.epub$") then
        UIManager:show(InfoMessage:new{
            text = _("Open an EPUB file first to inspect and repair it with Rebind."),
        })
        return
    end
    self:dispatch({ kind = fsm.EVENTS.START, book_path = doc_path })
end

function RebindPlugin:addToMainMenu(menu_items)
    menu_items.rebind = {
        text = _("Rebind EPUB Repair"),
        sorting_hint = "tools",
        sub_item_table = {
            {
                text = _("Inspect & Fix Current EPUB"),
                callback = function()
                    self:onRebindInspectCurrent()
                end,
            },
            {
                text_func = function()
                    if self.config.default_target == "kepub" then
                        return _("Default Target: Stock Kobo (KePub)")
                    end
                    return _("Default Target: KOReader (EPUB 3)")
                end,
                keep_menu_open = true,
                callback = function()
                    if self.config.default_target == "kepub" then
                        self.config.default_target = "epub3"
                    else
                        self.config.default_target = "kepub"
                    end
                    self:saveConfig()
                end,
            },
            {
                text_func = function()
                    return _("Default KePub Font Scale: ") .. scale_label(self.config.default_kepub_font_scale)
                end,
                keep_menu_open = true,
                callback = function()
                    self.config.default_kepub_font_scale = next_scale(self.config.default_kepub_font_scale)
                    self:saveConfig()
                end,
            },
            {
                text = _("Configure Pi / Remote Server URL"),
                callback = function()
                    self:promptServerUrl()
                end,
            },
        },
    }
end

function RebindPlugin:loadConfig()
    local defaults = {
        remote_url = "",
        default_target = "epub3",
        default_kepub_font_scale = "match_epub",
    }
    local f = io.open(self.settings_path, "r")
    if not f then
        return defaults
    end
    local raw = f:read("*a")
    f:close()
    local ok, parsed = pcall(JSON.decode, raw)
    if ok and type(parsed) == "table" then
        for k, v in pairs(defaults) do
            if parsed[k] == nil then
                parsed[k] = v
            end
        end
        return parsed
    end
    return defaults
end

function RebindPlugin:saveConfig()
    local f = io.open(self.settings_path, "w")
    if not f then
        return
    end
    f:write(JSON.encode(self.config))
    f:close()
end

function RebindPlugin:promptServerUrl()
    local dialog
    dialog = InputDialog:new{
        title = _("Rebind Server URL (Optional, e.g. http://raspberrypi.local:8080)"),
        input = self.config.remote_url or "",
        buttons = {
            {
                {
                    text = _("Cancel"),
                    callback = function()
                        UIManager:close(dialog)
                    end,
                },
                {
                    text = _("Save"),
                    is_enter_default = true,
                    callback = function()
                        self.config.remote_url = (dialog:getInputText() or ""):gsub("/+$", "")
                        self:saveConfig()
                        UIManager:close(dialog)
                        UIManager:show(InfoMessage:new{
                            text = _("Saved Rebind server URL."),
                            timeout = 2,
                        })
                    end,
                },
            },
        },
    }
    UIManager:show(dialog)
    dialog:onShowKeyboard()
end

function RebindPlugin:dispatch(event)
    local next_state, effects, err = fsm.transition(self.state, event)
    if err then
        UIManager:show(InfoMessage:new{ text = "Rebind FSM error: " .. tostring(err) })
        self.state = fsm.initial()
        return
    end
    self.state = next_state
    for _, eff in ipairs(effects or {}) do
        self:executeEffect(eff)
    end
end

function RebindPlugin:localBinaryPath()
    local plugin_dir = self.path or (DataStorage:getFullDataDir() .. "/plugins/rebind.koplugin")
    return plugin_dir .. "/bin/rebind"
end

function RebindPlugin:shellQuote(s)
    return "'" .. tostring(s):gsub("'", "'\\''") .. "'"
end

function RebindPlugin:executeEffect(eff)
    if eff.kind == "probe_backend" then
        local bin = self:localBinaryPath()
        local attr = lfs.attributes(bin)
        if attr and attr.mode == "file" then
            self:dispatch({
                kind = fsm.EVENTS.BACKEND_READY,
                backend = { mode = "local", target = bin },
            })
            return
        end
        if self.config.remote_url and self.config.remote_url ~= "" then
            self:dispatch({
                kind = fsm.EVENTS.BACKEND_READY,
                backend = { mode = "remote", target = self.config.remote_url },
            })
            return
        end
        self:dispatch({
            kind = fsm.EVENTS.BACKEND_UNAVAILABLE,
            error = _("Place the ARM static 'rebind' binary in rebind.koplugin/bin/rebind OR configure a Pi server URL."),
        })
        return
    end

    if eff.kind == "analyze_book" then
        local out_json, err
        if eff.backend.mode == "local" then
            local cmd = string.format(
                "%s analyze --json %s 2>/dev/null",
                self:shellQuote(eff.backend.target),
                self:shellQuote(eff.book_path)
            )
            local pipe = io.popen(cmd, "r")
            if pipe then
                out_json = pipe:read("*a")
                pipe:close()
            end
        else
            local file_bytes, read_err = read_all_bytes(eff.book_path)
            if not file_bytes then
                err = _("Cannot read EPUB: ") .. tostring(read_err)
            else
                local _, body, req_err = http_post_raw(
                    eff.backend.target .. "/api/direct/analyze",
                    file_bytes,
                    "application/epub+zip",
                    nil
                )
                if body then
                    out_json = body
                else
                    err = _("Server analyze failed: ") .. tostring(req_err)
                end
            end
        end

        if not out_json or out_json == "" then
            err = err or _("Failed to analyze EPUB with backend.")
            self:dispatch({ kind = fsm.EVENTS.ANALYSIS_ERR, error = err })
            return
        end

        local ok, report = pcall(JSON.decode, out_json)
        if not ok or type(report) ~= "table" then
            self:dispatch({ kind = fsm.EVENTS.ANALYSIS_ERR, error = _("Invalid JSON diagnosis returned.") })
            return
        end

        local bm_actions = {}
        local has_bm = false
        for _, bm in ipairs(report.backmatter_candidates or {}) do
            bm_actions[tostring(bm.spine_idx)] = bm.recommended_action or "keep"
            has_bm = true
        end

        local policy = {
            footnote_mode = "popup_single_appendix",
            tap_target_style = "bracketed",
            upgrade_to_epub3 = true,
            fix_hygiene = true,
            target_format = self.config.default_target or "epub3",
            kepub_font_scale = self.config.default_kepub_font_scale or "match_epub",
        }
        -- Only include backmatter_actions when non-empty so Lua's JSON encoder never emits `[]` for `{}`.
        if has_bm then
            policy.backmatter_actions = bm_actions
        end

        self:dispatch({
            kind = fsm.EVENTS.ANALYSIS_OK,
            report = report,
            policy = policy,
        })
        return
    end

    if eff.kind == "render_checklist" then
        local r = eff.report
        local m = r.metrics or {}
        local p = eff.policy
        local is_kepub = p.target_format == "kepub"
        local lines = {
            string.format(_("Title: %s"), (r.metadata and r.metadata.title) or "EPUB"),
            string.format(
                _("Current: %d files · ~%d ADE pages · Final chapter ends at %d%%"),
                m.spine_files or 0,
                m.estimated_ade_pages or 0,
                m.body_end_percent or 100
            ),
            "",
        }
        for _, f in ipairs(r.findings or {}) do
            table.insert(lines, "• " .. tostring(f.title))
        end
        table.insert(lines, "")
        if is_kepub then
            table.insert(lines, string.format(
                _("Output: Stock Kobo (.kepub.epub, %s) · Footnotes: %s"),
                scale_label(p.kepub_font_scale),
                tostring(p.footnote_mode)
            ))
            table.insert(lines, _("Original safely archived in .rebind-backups/ (hidden from Kobo)."))
        else
            table.insert(lines, string.format(
                _("Output: KOReader (EPUB 3, in-place reload) · Footnotes: %s"),
                tostring(p.footnote_mode)
            ))
            table.insert(lines, _("Original safely archived in .rebind-backups/."))
        end

        local dialog
        local fn_cycle = {
            popup_single_appendix = "popup_end_of_chapter",
            popup_end_of_chapter = "strip_footnotes",
            strip_footnotes = "keep_as_is",
            keep_as_is = "popup_single_appendix",
        }
        local has_bm_removals = p.backmatter_actions ~= nil

        local function clone_policy()
            local next_p = {}
            for k, v in pairs(p) do next_p[k] = v end
            return next_p
        end

        local format_row = {
            {
                text = is_kepub and _("For: Stock Kobo (KePub)") or _("For: KOReader (EPUB 3)"),
                callback = function()
                    UIManager:close(dialog)
                    local next_p = clone_policy()
                    next_p.target_format = is_kepub and "epub3" or "kepub"
                    self.config.default_target = next_p.target_format
                    self:saveConfig()
                    self:dispatch({ kind = fsm.EVENTS.UPDATE_POLICY, policy = next_p })
                end,
            },
        }
        if is_kepub then
            table.insert(format_row, {
                text = _("Font Size: ") .. scale_label(p.kepub_font_scale),
                callback = function()
                    UIManager:close(dialog)
                    local next_p = clone_policy()
                    next_p.kepub_font_scale = next_scale(p.kepub_font_scale)
                    self.config.default_kepub_font_scale = next_p.kepub_font_scale
                    self:saveConfig()
                    self:dispatch({ kind = fsm.EVENTS.UPDATE_POLICY, policy = next_p })
                end,
            })
        end

        dialog = ButtonDialog:new{
            title = table.concat(lines, "\n"),
            title_align = "left",
            buttons = {
                format_row,
                {
                    {
                        text = _("Cycle Footnotes Mode"),
                        callback = function()
                            UIManager:close(dialog)
                            local next_p = clone_policy()
                            next_p.footnote_mode = fn_cycle[p.footnote_mode] or "popup_single_appendix"
                            self:dispatch({ kind = fsm.EVENTS.UPDATE_POLICY, policy = next_p })
                        end,
                    },
                    {
                        text = has_bm_removals and _("Backmatter: Recommended") or _("Backmatter: Keep All"),
                        callback = function()
                            UIManager:close(dialog)
                            local next_p = clone_policy()
                            if has_bm_removals then
                                next_p.backmatter_actions = nil
                            else
                                local bm_actions = {}
                                local any_bm = false
                                for _, bm in ipairs(r.backmatter_candidates or {}) do
                                    bm_actions[tostring(bm.spine_idx)] = bm.recommended_action or "keep"
                                    any_bm = true
                                end
                                if any_bm then
                                    next_p.backmatter_actions = bm_actions
                                end
                            end
                            self:dispatch({ kind = fsm.EVENTS.UPDATE_POLICY, policy = next_p })
                        end,
                    },
                },
                {
                    {
                        text = _("Cancel"),
                        callback = function()
                            UIManager:close(dialog)
                            self:dispatch({ kind = fsm.EVENTS.CANCEL })
                        end,
                    },
                    {
                        text = is_kepub and _("Rebind for Stock Kobo") or _("Rebind & Reload"),
                        callback = function()
                            UIManager:close(dialog)
                            self:dispatch({ kind = fsm.EVENTS.APPLY_FIX })
                        end,
                    },
                },
            },
        }
        UIManager:show(dialog)
        return
    end

    if eff.kind == "run_fix" then
        local tmp_dir = DataStorage:getDataDir() .. "/cache/rebind"
        lfs.mkdir(tmp_dir)
        local policy_path = tmp_dir .. "/policy.json"
        local ext = (eff.policy.target_format == "kepub") and "kepub.epub" or "epub"
        local tmp_out = tmp_dir .. "/fixed." .. ext

        local pf = io.open(policy_path, "w")
        if not pf then
            self:dispatch({ kind = fsm.EVENTS.FIX_ERR, error = _("Cannot write temporary policy file.") })
            return
        end
        pf:write(JSON.encode(eff.policy))
        pf:close()

        local ok_exec = false
        local metrics = nil
        local fix_err_detail = nil

        if eff.backend.mode == "local" then
            local cmd = string.format(
                "%s fix %s -o %s --policy-json %s --json 2>/dev/null",
                self:shellQuote(eff.backend.target),
                self:shellQuote(eff.book_path),
                self:shellQuote(tmp_out),
                self:shellQuote(policy_path)
            )
            local pipe = io.popen(cmd, "r")
            if pipe then
                local raw = pipe:read("*a")
                pipe:close()
                local ok_j, parsed = pcall(JSON.decode, raw or "")
                if ok_j and type(parsed) == "table" and lfs.attributes(tmp_out) then
                    ok_exec = true
                    metrics = parsed
                end
            end
        else
            local file_bytes, read_err = read_all_bytes(eff.book_path)
            if file_bytes then
                local boundary = "RebindBoundary7MA4YWxkTrZu0gW"
                local payload = build_multipart(
                    boundary,
                    basename(eff.book_path),
                    file_bytes,
                    JSON.encode(eff.policy)
                )
                local _, ok_dl, req_err = http_post_raw(
                    eff.backend.target .. "/api/direct/fix",
                    payload,
                    "multipart/form-data; boundary=" .. boundary,
                    tmp_out
                )
                if ok_dl and lfs.attributes(tmp_out) then
                    ok_exec = true
                else
                    fix_err_detail = tostring(req_err)
                end
            else
                fix_err_detail = tostring(read_err)
            end
        end

        if ok_exec then
            self:dispatch({
                kind = fsm.EVENTS.FIX_OK,
                tmp_output_path = tmp_out,
                metrics = metrics,
            })
        else
            local msg = _("Rebind backend failed to produce fixed EPUB.")
            if fix_err_detail and fix_err_detail ~= "" then
                msg = msg .. " (" .. fix_err_detail .. ")"
            end
            self:dispatch({ kind = fsm.EVENTS.FIX_ERR, error = msg })
        end
        return
    end

    if eff.kind == "atomic_swap_and_reload" then
        lfs.mkdir(parent_dir(eff.backup_path))
        if not lfs.attributes(eff.backup_path) then
            local ok_bak, bak_err = move_file(eff.book_path, eff.backup_path)
            if not ok_bak then
                self:dispatch({ kind = fsm.EVENTS.SWAP_ERR, error = tostring(bak_err) })
                return
            end
        else
            os.remove(eff.book_path)
        end

        local ok_mv, mv_err = move_file(eff.tmp_output_path, eff.book_path)
        if not ok_mv then
            self:dispatch({ kind = fsm.EVENTS.SWAP_ERR, error = tostring(mv_err) })
            return
        end

        local ok_reload = pcall(function()
            if self.ui and self.ui.reloadDocument then
                self.ui:reloadDocument()
            else
                UIManager:broadcastEvent(Event:new("ReloadDocument"))
            end
        end)
        if not ok_reload then
            self:dispatch({ kind = fsm.EVENTS.SWAP_ERR, error = _("Failed to reload repaired EPUB.") })
            return
        end

        self:dispatch({ kind = fsm.EVENTS.SWAP_OK })
        return
    end

    if eff.kind == "export_kepub_and_archive_original" then
        lfs.mkdir(parent_dir(eff.backup_path))
        -- Archive original into hidden `.rebind-backups/` so stock Kobo doesn't show duplicates.
        if not lfs.attributes(eff.backup_path) then
            local ok_bak, bak_err = move_file(eff.book_path, eff.backup_path)
            if not ok_bak then
                self:dispatch({ kind = fsm.EVENTS.SWAP_ERR, error = tostring(bak_err) })
                return
            end
        else
            os.remove(eff.book_path)
        end

        local ok_mv, mv_err = move_file(eff.tmp_output_path, eff.output_path)
        if not ok_mv then
            self:dispatch({ kind = fsm.EVENTS.SWAP_ERR, error = tostring(mv_err) })
            return
        end

        self:dispatch({ kind = fsm.EVENTS.SWAP_OK })
        return
    end

    if eff.kind == "rollback_backup" then
        if eff.output_path and eff.output_path ~= eff.book_path then
            os.remove(eff.output_path)
        end
        if lfs.attributes(eff.backup_path) then
            os.remove(eff.book_path)
            move_file(eff.backup_path, eff.book_path)
        end
        self:dispatch({ kind = fsm.EVENTS.ROLLBACK_DONE })
        return
    end

    if eff.kind == "show_done" then
        local stats = ""
        if eff.metrics and eff.metrics.before_metrics and eff.metrics.after_metrics then
            stats = string.format(
                _("\n%d -> %d ADE pages · Final chapter ends at %d%%."),
                eff.metrics.before_metrics.estimated_ade_pages or 0,
                eff.metrics.after_metrics.estimated_ade_pages or 0,
                eff.metrics.after_metrics.body_end_percent or 100
            )
        end
        local msg
        if eff.output_mode == "export_kepub" then
            msg = string.format(
                _("Saved for Stock Kobo: %s%s\nOriginal archived in .rebind-backups/.\nExit to Kobo Home and tap Rescan Books (NickelMenu) or reboot to import."),
                basename(eff.output_path or ""),
                stats
            )
        else
            msg = string.format(
                _("Book repaired and reloaded!%s\nOriginal archived in .rebind-backups/."),
                stats
            )
        end
        UIManager:show(InfoMessage:new{ text = msg })
        return
    end

    if eff.kind == "show_error" then
        UIManager:show(InfoMessage:new{ text = "Rebind: " .. tostring(eff.message) })
    end
end

return RebindPlugin
