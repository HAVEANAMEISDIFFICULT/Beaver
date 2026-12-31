-- Beaver 外部 MPV 播放进度回传脚本
-- 通过 stdout 输出单行 BEAVER_MPV_EVENT:{json} 供 beaver-app 实时同步至媒体服务器与 Trakt/Simkl/WeTrakr

local last_pos = 0
local last_dur = 0
local last_paused = false

local function emit(event_name)
    local pos = mp.get_property_number("time-pos", last_pos) or 0
    local dur = mp.get_property_number("duration", last_dur) or 0
    local paused = mp.get_property_bool("pause", last_paused)
    last_pos = pos
    last_dur = dur
    last_paused = paused
    local json = string.format(
        '{"event":"%s","position":%.3f,"duration":%.3f,"paused":%s}',
        event_name,
        pos,
        dur,
        paused and "true" or "false"
    )
    io.write("BEAVER_MPV_EVENT:" .. json .. "\n")
    io.flush()
end

mp.register_event("file-loaded", function()
    emit("start")
end)

mp.observe_property("pause", "bool", function(_, val)
    if val ~= nil then
        last_paused = val
        emit(val and "pause" or "resume")
    end
end)

mp.register_event("seek", function()
    emit("seek")
end)

mp.register_event("end-file", function()
    emit("stop")
end)

mp.add_periodic_timer(5, function()
    if not last_paused then
        emit("tick")
    end
end)
