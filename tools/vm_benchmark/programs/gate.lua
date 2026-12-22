if #INPUT < 6 or string.byte(INPUT, 1) ~= 107 or string.byte(INPUT, 2) ~= 45 then
  return "no"
end
local sum = 0
for i = 2, #INPUT - 1 do
  sum = sum + string.byte(INPUT, i + 1) * i
end
if sum % 3 == 0 then
  return "yes"
end
return "no"
