-- The web combinator's own GUI. It replaces the decider GUI, whose conditions the script owns. GUI events are
-- input actions, so changing a combinator from here is deterministic.

local combinators = require('scripts.combinators')

local gui = {}

local FRAME = 'fctl-web-combinator'
local MODES = { 'in', 'out', 'both' }
local MODE_LABEL = { ['in'] = 'gui-mode-in', out = 'gui-mode-out', both = 'gui-mode-both' }

local function close(player)
  local frame = player.gui.screen[FRAME]
  if frame then
    frame.destroy()
  end
end

--- on_gui_opened for a web combinator: swap the vanilla GUI for ours.
function gui.open(player, entity)
  close(player)
  local rec = combinators.get(entity.unit_number)
  if not rec then
    return
  end
  local frame = player.gui.screen.add({
    type = 'frame',
    name = FRAME,
    direction = 'vertical',
    caption = { 'factorio-control.gui-title' },
    tags = { unit = entity.unit_number },
  })
  frame.auto_center = true
  local channel = frame.add({ type = 'flow', direction = 'horizontal' })
  channel.add({ type = 'label', caption = { 'factorio-control.gui-channel' }, tooltip = { 'factorio-control.gui-channel-tooltip' } })
  channel.add({
    type = 'textfield',
    name = 'fctl-channel',
    text = rec.channel,
    tags = { unit = entity.unit_number },
  })
  local modes = frame.add({ type = 'flow', direction = 'horizontal' })
  modes.add({ type = 'label', caption = { 'factorio-control.gui-mode' } })
  for _, mode in ipairs(MODES) do
    modes.add({
      type = 'radiobutton',
      name = 'fctl-mode-' .. mode,
      caption = { 'factorio-control.' .. MODE_LABEL[mode] },
      state = rec.mode == mode,
      tags = { unit = entity.unit_number, mode = mode },
    })
  end
  local state = combinators.state(rec.channel)
  frame.add({ type = 'label', caption = { 'factorio-control.gui-inputs', #state.inputs } })
  frame.add({ type = 'label', caption = { 'factorio-control.gui-outputs', #state.outputs } })
  player.opened = frame
end

local function apply_channel(element)
  local unit = element.tags.unit
  local rec = combinators.get(unit)
  if rec and element.text ~= rec.channel then
    combinators.configure(unit, element.text:sub(1, combinators.MAX_CHANNEL), rec.mode)
  end
end

--- on_gui_closed: save the channel text and close.
function gui.closed(player, element)
  if element and element.valid and element.name == FRAME then
    local field = element.children[1]['fctl-channel']
    apply_channel(field)
    close(player)
  end
end

function gui.confirmed(element)
  if element.name == 'fctl-channel' then
    apply_channel(element)
  end
end

function gui.checked(element)
  local mode = element.tags and element.tags.mode
  if not mode then
    return
  end
  local rec = combinators.get(element.tags.unit)
  if not rec then
    return
  end
  for _, sibling in pairs(element.parent.children) do
    if sibling.type == 'radiobutton' then
      sibling.state = sibling == element
    end
  end
  combinators.configure(element.tags.unit, rec.channel, mode)
end

return gui
