local logger     = require("logger")
local millennium = require("millennium")
local core       = require("core_runner")

---@ffi
--- Return the bundled PatchVault SVG icon markup.
---@return string
function pvGetIconSvg()
    return millennium.assets.read("resources/icon.svg") or ""
end

---@ffi
--- Generic JSON-RPC bridge to patchvault-core.
--- Takes method name and JSON-encoded params string; returns JSON-encoded RpcEnvelope string.
---@param method string
---@param params_json string
---@return string
function pvRpc(method, params_json)
    -- Avoid logging credential payloads.
    if method == "account_login_jast" or method == "account_save_session" then
        logger:info("PatchVault RPC: " .. method .. " (credentials redacted)")
    else
        logger:info("PatchVault RPC: " .. method)
    end

    return core.call_rpc_raw(method, params_json)
end
