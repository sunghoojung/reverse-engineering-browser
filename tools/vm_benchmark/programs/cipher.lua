local key = "owlet"
local out = ""
local last = 113
for i = 0, #INPUT - 1 do
  local c = string.byte(INPUT, i + 1) ~ string.byte(key, i % #key + 1)
  c = (c + last + i * 7) & 255
  last = c
  out = out .. c .. "."
end
return out
