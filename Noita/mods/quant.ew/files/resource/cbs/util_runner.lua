-- Used for util.run_in_new_context(code). Report both compilation errors and
-- exceptions in the invoked script, without copying generated code into logs.
local f, reason = loadfile("data/ew_code_tmp.lua")
local ok = false
if f then
    ok, reason = pcall(f)
end
if not ok then
    print("Failed to call code passed to util.run_in_new_context " .. tostring(reason))
end
