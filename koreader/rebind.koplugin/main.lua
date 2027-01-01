-- KOReader plugin shell for Rebind.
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
local lfs = require("libs/liblfs")
local _ = require("gettext")

local fsm = require("fsm")

local RebindPlugin = WidgetContainer:extend{
    name = "rebind",
    is_doc_only = false,
}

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
                text = _("Configure Pi / Remote Server URL"),
                callback = function()
                    self:promptServerUrl()
                end,
            },
        },
    }
end

function RebindPlugin:loadConfig()
    local f = io.open(self.settings_path, "r")
    if not f then
        return { remote_url = "" }
    end
    local raw = f:read("*a")
    f:close()
    local ok, parsed = pcall(JSON.decode, raw)
    if ok and type(parsed) == "table" then
        return parsed
    end
    return { remote_url = "" }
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
            local cmd = string.format(
                "curl -fsS -X POST --data-binary @%s %s 2>/dev/null",
                self:shellQuote(eff.book_path),
                self:shellQuote(eff.backend.target .. "/api/direct/analyze")
            )
            local pipe = io.popen(cmd, "r")
            if pipe then
                out_json = pipe:read("*a")
                pipe:close()
            end
        end

        if not out_json or out_json == "" then
            err = _("Failed to analyze EPUB with backend.")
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
            target_format = "epub3",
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
        table.insert(lines, string.format(_("Footnotes: %s · Original backed up to .orig.epub"), tostring(p.footnote_mode)))

        local dialog
        local fn_cycle = {
            popup_end_of_chapter = "popup_single_appendix",
            popup_single_appendix = "strip_footnotes",
            strip_footnotes = "keep_as_is",
            keep_as_is = "popup_end_of_chapter",
        }
        local has_bm_removals = p.backmatter_actions ~= nil

        dialog = ButtonDialog:new{
            title = table.concat(lines, "\n"),
            title_align = "left",
            buttons = {
                {
                    {
                        text = _("Cycle Footnotes Mode"),
                        callback = function()
                            UIManager:close(dialog)
                            local next_p = {}
                            for k, v in pairs(p) do next_p[k] = v end
                            next_p.footnote_mode = fn_cycle[p.footnote_mode] or "popup_end_of_chapter"
                            self:dispatch({ kind = fsm.EVENTS.UPDATE_POLICY, policy = next_p })
                        end,
                    },
                    {
                        text = has_bm_removals and _("Backmatter: Recommended") or _("Backmatter: Keep All"),
                        callback = function()
                            UIManager:close(dialog)
                            local next_p = {}
                            for k, v in pairs(p) do next_p[k] = v end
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
                        text = _("Rebind & Reload"),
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
        local tmp_out = tmp_dir .. "/fixed.epub"

        local pf = io.open(policy_path, "w")
        if not pf then
            self:dispatch({ kind = fsm.EVENTS.FIX_ERR, error = _("Cannot write temporary policy file.") })
            return
        end
        pf:write(JSON.encode(eff.policy))
        pf:close()

        local ok_exec = false
        local metrics = nil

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
            local cmd = string.format(
                "curl -fsS -X POST -F file=@%s -F policy=%s -o %s %s 2>/dev/null",
                self:shellQuote(eff.book_path),
                self:shellQuote(JSON.encode(eff.policy)),
                self:shellQuote(tmp_out),
                self:shellQuote(eff.backend.target .. "/api/direct/fix")
            )
            local res = os.execute(cmd)
            if (res == 0 or res == true) and lfs.attributes(tmp_out) then
                ok_exec = true
            end
        end

        if ok_exec then
            self:dispatch({
                kind = fsm.EVENTS.FIX_OK,
                tmp_output_path = tmp_out,
                metrics = metrics,
            })
        else
            self:dispatch({ kind = fsm.EVENTS.FIX_ERR, error = _("Rebind backend failed to produce fixed EPUB.") })
        end
        return
    end

    if eff.kind == "atomic_swap_and_reload" then
        -- Mandatory backup of original file BEFORE replacing.
        if not lfs.attributes(eff.backup_path) then
            local ok_bak, bak_err = os.rename(eff.book_path, eff.backup_path)
            if not ok_bak then
                self:dispatch({ kind = fsm.EVENTS.SWAP_ERR, error = tostring(bak_err) })
                return
            end
        else
            os.remove(eff.book_path)
        end

        local ok_mv, mv_err = os.rename(eff.tmp_output_path, eff.book_path)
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

    if eff.kind == "rollback_backup" then
        if lfs.attributes(eff.backup_path) then
            os.remove(eff.book_path)
            os.rename(eff.backup_path, eff.book_path)
        end
        self:dispatch({ kind = fsm.EVENTS.ROLLBACK_DONE })
        return
    end

    if eff.kind == "show_done" then
        local msg = _("Book repaired and reloaded!")
        if eff.metrics and eff.metrics.before_metrics and eff.metrics.after_metrics then
            msg = string.format(
                _("Rebound! %d -> %d ADE pages · Final chapter now ends at %d%%.\nOriginal backed up to .orig.epub."),
                eff.metrics.before_metrics.estimated_ade_pages or 0,
                eff.metrics.after_metrics.estimated_ade_pages or 0,
                eff.metrics.after_metrics.body_end_percent or 100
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
