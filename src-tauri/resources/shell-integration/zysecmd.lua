-- zysecmd Clink integration (loaded via CLINK_PATH without touching user %LOCALAPPDATA%\clink)
if os.getenv("ZYSECMD_CLINK_INTEGRATION") ~= "1" then
    return
end
if _G.__zysecmd_clink_loaded then
    return
end
_G.__zysecmd_clink_loaded = true

if not clink or not clink.promptfilter or not clink.onendedit then
    return
end

local ESC = string.char(27)
local BEL = string.char(7)
local B64_CHARS = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"

local function b64encode(data)
    local out = {}
    local len = #data
    local i = 1
    while i <= len do
        local b1 = string.byte(data, i)
        local b2 = (i + 1 <= len) and string.byte(data, i + 1) or nil
        local b3 = (i + 2 <= len) and string.byte(data, i + 2) or nil
        local n = b1 * 65536 + (b2 or 0) * 256 + (b3 or 0)
        local c1 = math.floor(n / 262144) % 64 + 1
        local c2 = math.floor(n / 4096) % 64 + 1
        local c3 = math.floor(n / 64) % 64 + 1
        local c4 = n % 64 + 1
        out[#out + 1] = B64_CHARS:sub(c1, c1)
        out[#out + 1] = B64_CHARS:sub(c2, c2)
        out[#out + 1] = b2 and B64_CHARS:sub(c3, c3) or "="
        out[#out + 1] = b3 and B64_CHARS:sub(c4, c4) or "="
        i = i + 3
    end
    return table.concat(out)
end

local function emit_seq(seq)
    if type(clink.print) == "function" and NONL ~= nil then
        clink.print(seq, NONL)
    else
        io.write(seq)
        io.flush()
    end
end

local function percent_encode_path(path)
    local normalized = path:gsub("\\", "/")
    return (normalized:gsub("([^%w%-%._~/:])", function(c)
        return string.format("%%%02X", string.byte(c))
    end))
end

local has_run = false
local announced = false

local pf = clink.promptfilter(99)
function pf:filter(prompt)
    prompt = prompt or ""
    local prefix = ""

    if not announced then
        announced = true
        prefix = prefix .. ESC .. "]6973;clink;1" .. BEL
    end

    if has_run then
        has_run = false
        if type(os.geterrorlevel) == "function" then
            local ok, ec = pcall(os.geterrorlevel)
            if ok and type(ec) == "number" then
                prefix = prefix .. ESC .. "]133;D;" .. tostring(math.floor(ec)) .. BEL
            else
                prefix = prefix .. ESC .. "]133;D" .. BEL
            end
        else
            prefix = prefix .. ESC .. "]133;D" .. BEL
        end
    end

    if type(os.getcwd) == "function" and not prompt:find("]7;", 1, true) then
        local ok, cwd = pcall(os.getcwd)
        if ok and type(cwd) == "string" and #cwd > 0 then
            prefix = prefix .. ESC .. "]7;file:///" .. percent_encode_path(cwd) .. BEL
        end
    end

    if prompt:find("]133;A", 1, true) then
        return prefix .. prompt, false
    end
    return prefix .. ESC .. "]133;A" .. BEL .. prompt .. ESC .. "]133;B" .. BEL, false
end

clink.onendedit(function(line)
    has_run = true
    if type(line) == "string" and #line > 0 then
        emit_seq(ESC .. "]6973;cmd;" .. b64encode(line) .. BEL .. ESC .. "]133;C" .. BEL)
    else
        emit_seq(ESC .. "]133;C" .. BEL)
    end
end)
