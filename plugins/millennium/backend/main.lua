local logger     = require("logger")
local millennium = require("millennium")
local core       = require("core_runner")

-- Register @ffi RPC functions
require("rpc_functions")

local function on_load()
    logger:info("PatchVault loaded on Millennium " .. millennium.version())
    local bin = core.init()
    logger:info("PatchVault core binary: " .. tostring(bin))
    millennium.ready()
end

local function on_unload()
    logger:info("PatchVault unloaded")
end

local function on_frontend_loaded()
    logger:info("PatchVault Millennium frontend connected")
end

return {
    on_load = on_load,
    on_unload = on_unload,
    on_frontend_loaded = on_frontend_loaded,
}
