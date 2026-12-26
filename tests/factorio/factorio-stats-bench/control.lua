-- Synthetic statistics load for measuring the exporter's cost. Every planet gets a surface, plus extra
-- surfaces standing in for space platforms, and every item at every quality and every fluid changes on every
-- surface once per game second. That is far busier than any real base, so it bounds the cost from above.
-- config.lua (written by the benchmark runner) can make only every `sparse`-th of them change, to model a big
-- but real base; the rest still hold non-zero totals, so the exporter reads them all.

local config = require('config')
local EXTRA_SURFACES = 20
local SPARSE = config.sparse or 1

-- Process-local: rebuilt after load, deterministically, from the surfaces and prototypes.
local flows

local function qualities()
  local list = {}
  for name, quality in pairs(prototypes.quality) do
    if not quality.hidden then
      list[#list + 1] = name
    end
  end
  return list
end

--- Every flow, and the ones that change each second. Reads only: also runs after load, which must not
--- change game state.
local function build_flows()
  flows = {}
  local all = {}
  local force = game.forces.player
  local quality_names = qualities()
  for _, surface in pairs(game.surfaces) do
    local items = force.get_item_production_statistics(surface)
    local fluids = force.get_fluid_production_statistics(surface)
    for name, item in pairs(prototypes.item) do
      if not item.hidden then
        for _, quality in ipairs(quality_names) do
          all[#all + 1] = { items, { name = name, quality = quality } }
        end
      end
    end
    for name, fluid in pairs(prototypes.fluid) do
      if not fluid.hidden then
        all[#all + 1] = { fluids, name }
      end
    end
  end
  for i, flow in ipairs(all) do
    if i % SPARSE == 0 then
      flows[#flows + 1] = flow
    end
  end
  return all
end

script.on_init(function()
  for _, planet in pairs(game.planets) do
    planet.create_surface()
  end
  for i = 1, EXTRA_SURFACES do
    game.create_surface('bench-' .. i)
  end
  -- Every flow starts with a total, as in a base that has made everything at some point.
  for _, flow in ipairs(build_flows()) do
    flow[1].on_flow(flow[2], 1)
  end
  -- Build and kill counts: every entity once per surface. These stay constant afterwards.
  local force = game.forces.player
  for _, surface in pairs(game.surfaces) do
    local built = force.get_entity_build_count_statistics(surface)
    local killed = force.get_kill_count_statistics(surface)
    for name, entity in pairs(prototypes.entity) do
      if not entity.hidden then
        built.on_flow({ name = name, quality = 'normal' }, 1)
        killed.on_flow({ name = name, quality = 'normal' }, 1)
      end
    end
  end
end)

script.on_event(defines.events.on_tick, function(event)
  if not flows then
    build_flows()
    log('factorio-stats-bench: ' .. #flows .. ' changing flows on ' .. #game.surfaces .. ' surfaces')
  end
  -- A daemon's part, when measuring UDP: a greeting, then a confirmation for whatever was sent.
  if config.udp and event.tick % 10 == 0 then
    remote.call('factorio-stats', 'receive', config.udp, '{"hello":"be","stream":"be","ack":1000000}')
  end
  -- Each flow once per 60 ticks: produce 5, consume 3.
  local slot = event.tick % 60
  for i = slot + 1, #flows, 60 do
    local f = flows[i]
    f[1].on_flow(f[2], 5)
    f[1].on_flow(f[2], -3)
  end
end)
