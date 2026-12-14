-- Cleaning text from the web before it is shown in game.

local text = {}

-- Rich text tags that only display something. Anything else (fonts, colors, images of arbitrary paths, and
-- tags added in future versions) is removed.
local ALLOWED_TAGS = {
  item = true,
  fluid = true,
  entity = true,
  recipe = true,
  technology = true,
  ['virtual-signal'] = true,
  quality = true,
  planet = true,
  ['space-location'] = true,
  gps = true,
}

--- Cut a UTF-8 string to at most `max` bytes without splitting a character.
function text.truncate(s, max)
  if #s <= max then
    return s
  end
  local cut = max
  -- Step back over continuation bytes (10xxxxxx) so the cut lands before a character's first byte.
  while cut > 0 do
    local b = s:byte(cut + 1)
    if not b or b < 0x80 or b >= 0xC0 then
      break
    end
    cut = cut - 1
  end
  return s:sub(1, cut)
end

--- Control characters become spaces, rich text tags not in the allowlist are removed, and the result is at most
--- `max` bytes.
--- @param s string
--- @param max integer
--- @return string
function text.sanitize(s, max)
  s = s:gsub('%c', ' ')
  s = s:gsub('%[/?([%w%-]+)[^%]]*%]', function(tag)
    if ALLOWED_TAGS[tag] then
      return nil -- keep the match as is
    end
    return ''
  end)
  return text.truncate(s, max)
end

return text
