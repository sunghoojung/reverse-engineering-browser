local n = #INPUT
for i = 1, #INPUT do
  n = n + string.byte(INPUT, i)
end
local steps = 0
local peak = n
while n ~= 1 do
  if n % 2 == 0 then
    n = n // 2
  else
    n = n * 3 + 1
  end
  if n > peak then
    peak = n
  end
  steps = steps + 1
end
return steps * 100000 + peak
