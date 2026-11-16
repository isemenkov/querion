-- Shapes and their areas.
local M = {}

local limit = 10

function M.area(w, h)
  if w > limit then
    return nil
  end
  return w * h
end

function M:scale(factor)
  for i = 1, 3 do
    self.size = self.size * factor
  end
end

local point = { x = 1, y = 2.5 }

local double = function(a)
  return a * 2
end

print("area", M.area(2, 3), point.x)

return M
