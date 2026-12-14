-- Roles a web principal can hold, weakest first. The daemon authenticates principals and states their role;
-- the mod only checks it against what each action needs and what in-game admins allow.

local roles = {}

roles.ORDER = { observe = 1, interact = 2, player = 3, admin = 4 }

function roles.valid(role)
  return roles.ORDER[role] ~= nil
end

--- Whether `have` is at least `need`.
function roles.at_least(have, need)
  return (roles.ORDER[have] or 0) >= roles.ORDER[need]
end

--- The map setting that lets in-game admins switch off everything a role allows, or nil for `observe`.
roles.SETTING = {
  interact = 'fctl-allow-interact',
  player = 'fctl-allow-player',
  admin = 'fctl-allow-admin',
}

return roles
