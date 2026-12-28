local fs         = require("fs")
local logger     = require("logger")
local millennium = require("millennium")
local utils      = require("utils")

local M = {}
local cached_binary = nil
local cached_steam_path = nil

function M.init()
    cached_steam_path = millennium.steam_path() or ""
    return M.resolve_binary()
end

local function json_quote_str(s)
    local str = tostring(s or "")
    str = str
        :gsub("\\", "\\\\")
        :gsub('"', '\\"')
        :gsub("\n", "\\n")
        :gsub("\r", "\\r")
        :gsub("\t", "\\t")
    return '"' .. str .. '"'
end

local function is_windows()
    return package.config:sub(1, 1) == "\\"
end

local function path_sep()
    return is_windows() and "\\" or "/"
end

local function join_path(...)
    local sep = path_sep()
    local parts = { ... }
    return table.concat(parts, sep)
end

local function shell_quote(str)
    if is_windows() then
        return '"' .. tostring(str):gsub('"', '\\"') .. '"'
    else
        return "'" .. tostring(str):gsub("'", "'\\''") .. "'"
    end
end

local function plugin_runtime_dir()
    if is_windows() then
        local local_app = utils.getenv("LOCALAPPDATA") or utils.getenv("APPDATA")
        if local_app and local_app ~= "" then
            return join_path(local_app, "patchvault")
        end
    else
        local xdg_cache = utils.getenv("XDG_CACHE_HOME")
        if xdg_cache and xdg_cache ~= "" then
            return join_path(xdg_cache, "patchvault")
        end
        local home = utils.getenv("HOME")
        if home and home ~= "" then
            return join_path(home, ".cache", "patchvault")
        end
    end
    local backend_dir = utils.get_backend_path()
    if backend_dir and backend_dir ~= "" then
        return backend_dir
    end
    return fs.current_path() or "."
end

--- Resolve or unpack `patchvault-core` binary for the current OS.
--- Re-extracts automatically whenever the bundled `.star` asset size changes on plugin update.
function M.resolve_binary()
    if cached_binary and fs.exists(cached_binary) then
        return cached_binary
    end
    local bin_name = is_windows() and "patchvault-core.exe" or "patchvault-core"
    local runtime_dir = plugin_runtime_dir()
    local bin_dir = join_path(runtime_dir, "bin")
    local unpacked_path = join_path(bin_dir, bin_name)
    local stamp_path = join_path(bin_dir, ".asset-size")

    local asset_key = "resources/bin/" .. bin_name
    if not is_windows() and fs.exists("/System/Library/CoreServices/SystemVersion.plist") then
        asset_key = "resources/bin/patchvault-core-macos"
        stamp_path = join_path(bin_dir, ".macos-asset-size")
    end
    local expected_size = millennium.assets.size and millennium.assets.size(asset_key) or nil
    local needs_extract = not fs.exists(unpacked_path)

    if not needs_extract and expected_size then
        local existing_stamp = utils.read_file(stamp_path)
        if tostring(existing_stamp or "") ~= tostring(expected_size) then
            needs_extract = true
        end
    end

    if not needs_extract then
        cached_binary = unpacked_path
        return unpacked_path
    end

    local bundled_bytes = millennium.assets.read(asset_key)
    if bundled_bytes and #bundled_bytes > 0 then
        fs.create_directories(bin_dir)
        local tmp_bin = unpacked_path .. ".tmp." .. utils.uuid()
        local ok, write_err = utils.write_file(tmp_bin, bundled_bytes)
        if ok then
            if not is_windows() then
                os.execute("chmod +x " .. shell_quote(tmp_bin))
            end
            local renamed = os.rename(tmp_bin, unpacked_path)
            if not renamed then
                pcall(fs.remove, unpacked_path)
                os.rename(tmp_bin, unpacked_path)
            end
            utils.write_file(stamp_path, tostring(#bundled_bytes))
            logger:info("Extracted bundled patchvault-core to " .. unpacked_path)
            cached_binary = unpacked_path
            return unpacked_path
        else
            pcall(fs.remove, tmp_bin)
            logger:error("Failed extracting bundled core binary: " .. tostring(write_err))
        end
    end

    -- Fallback: check local dev build or PATH.
    local dev_candidates = {
        join_path(runtime_dir, "..", "..", "target", "release", bin_name),
        join_path(runtime_dir, "..", "..", "..", "target", "release", bin_name),
    }
    for _, candidate in ipairs(dev_candidates) do
        if fs.exists(candidate) then
            return candidate
        end
    end

    return bin_name
end

--- Invoke `patchvault-core` via JSON-RPC using a short-lived temp request file.
--- Passes `params_json` verbatim with zero external JSON library dependencies.
---@param method string
---@param params_json string|nil
---@return string json_envelope Raw JSON string `{"ok":true,"result":...}` or `{"ok":false,"error":"..."}`
function M.call_rpc_raw(method, params_json)
    local runtime_dir = plugin_runtime_dir()
    local tmp_dir = join_path(runtime_dir, "tmp")
    fs.create_directories(tmp_dir)

    local clean_params = "{}"
    if type(params_json) == "string" then
        local trimmed_in = params_json:match("^%s*(.-)%s*$")
        if trimmed_in and trimmed_in ~= "" then
            clean_params = trimmed_in
        end
    end

    local req_id = utils.uuid()
    local req_path = join_path(tmp_dir, "rpc-" .. req_id .. ".req.json")
    local out_path = join_path(tmp_dir, "rpc-" .. req_id .. ".out.json")
    local payload = string.format('{"method":%s,"params":%s}', json_quote_str(method), clean_params)

    local ok, write_err = utils.write_file(req_path, payload)
    if not ok then
        return string.format('{"ok":false,"error":%s}', json_quote_str("Failed to write RPC request: " .. tostring(write_err)))
    end

    local binary = M.resolve_binary()
    if cached_steam_path == nil then
        cached_steam_path = millennium.steam_path() or ""
    end
    local steam_path = cached_steam_path
    local cmd_parts = { shell_quote(binary) }
    if steam_path and steam_path ~= "" and fs.exists(join_path(steam_path, "steamapps")) then
        table.insert(cmd_parts, "--steam-root")
        table.insert(cmd_parts, shell_quote(steam_path))
    end
    table.insert(cmd_parts, "rpc")
    table.insert(cmd_parts, "--input")
    table.insert(cmd_parts, shell_quote(req_path))

    -- Redirect stdout to a temp file instead of piping through utils.exec so large
    -- payloads (e.g. 400+ game libraries) can never hit OS pipe buffer deadlocks.
    local redir = is_windows()
        and (" > " .. shell_quote(out_path) .. " 2>nul")
        or (" > " .. shell_quote(out_path) .. " 2>/dev/null")
    local cmd = table.concat(cmd_parts, " ") .. redir
    local exec_status = os.execute(cmd)

    local stdout = utils.read_file(out_path)

    -- Always remove temp files promptly (request file may contain login credentials).
    pcall(fs.remove, req_path)
    pcall(fs.remove, out_path)

    if not stdout or stdout == "" then
        return string.format(
            '{"ok":false,"error":%s}',
            json_quote_str("patchvault-core returned empty output (status=" .. tostring(exec_status) .. ")")
        )
    end

    local trimmed = stdout:match("^%s*(.-)%s*$")
    return trimmed
end

return M
