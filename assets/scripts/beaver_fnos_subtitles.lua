-- Beaver 外部 MPV 飞牛/独立鉴权外挂字幕挂接脚本
-- 支持通过 --script-opts=beaver_subs_file=<json路径> 传入包含独立 headers 的字幕数组，
-- 在 file-loaded 后临时切换 http-header-fields 加载字幕并立即恢复视频请求头。

local utils = require 'mp.utils'
local options = require 'mp.options'

local opts = {
    beaver_subs_file = "",
}
options.read_options(opts, "beaver_fnos")

local function load_external_subs()
    if not opts.beaver_subs_file or opts.beaver_subs_file == "" then
        return
    end
    local f = io.open(opts.beaver_subs_file, "r")
    if not f then
        return
    end
    local content = f:read("*a")
    f:close()
    local list = utils.parse_json(content)
    if type(list) ~= "table" then
        return
    end

    local orig_headers = mp.get_property("http-header-fields", "")
    for _, sub in ipairs(list) do
        if type(sub) == "table" and sub.url then
            if type(sub.http_headers) == "table" and #sub.http_headers > 0 then
                local parts = {}
                for _, pair in ipairs(sub.http_headers) do
                    if type(pair) == "table" and #pair >= 2 then
                        table.insert(parts, tostring(pair[1]) .. ": " .. tostring(pair[2]))
                    end
                end
                if #parts > 0 then
                    mp.set_property("http-header-fields", table.concat(parts, ","))
                end
            end
            local title = sub.title or ""
            mp.commandv("sub-add", tostring(sub.url), "auto", tostring(title))
            mp.set_property("http-header-fields", orig_headers)
        end
    end
end

mp.register_event("file-loaded", load_external_subs)
