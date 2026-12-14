-- End-to-end scenario for daemon/tests/factorio.rs. Produces known statistics with the exporter paused, then
-- resumes it, like a server adding the mod to an existing save: the first two minutes have to come from
-- backfill, the rest is recorded live. Production then stops, and the exact final counters are written for
-- the daemon test to compare against.

local RESUME_AT = 7200
local STOP_AT = 16200 -- no production after this, so the final counters are stable
local FINISH_AFTER = 16500 -- force a last collection cycle here, finish once it is written

local function item_stats()
  return game.forces.player.get_item_production_statistics('nauvis')
end

local function snapshot(stats)
  return { input = stats.input_quality_counts, output = stats.output_quality_counts }
end

script.on_init(function()
  remote.call('factorio-stats', 'pause')
end)

script.on_event(defines.events.on_tick, function(event)
  local tick = event.tick
  if tick < STOP_AT and tick % 60 == 30 then
    local items = item_stats()
    items.on_flow({ name = 'iron-plate', quality = 'normal' }, 10)
    items.on_flow({ name = 'iron-plate', quality = 'normal' }, -2)
    game.forces.player.get_fluid_production_statistics('nauvis').on_flow('water', 100)
    if tick >= RESUME_AT then
      items.on_flow({ name = 'iron-plate', quality = 'uncommon' }, 1)
    end
  end
  if tick == RESUME_AT then
    remote.call('factorio-stats', 'resume')
  end
  if tick == 12000 then
    game.forces.player.get_kill_count_statistics('nauvis').on_flow({ name = 'small-biter', quality = 'normal' }, 3)
  end
  if tick == FINISH_AFTER then
    remote.call('factorio-stats', 'cycle')
  end
  if tick > FINISH_AFTER then
    local status = remote.call('factorio-stats', 'status')
    if status.pending == 0 and not status.backfill then
      remote.call('factorio-stats', 'flush')
      helpers.write_file(
        'factorio-stats-e2e/expected.json',
        helpers.table_to_json({
          world = status.world,
          resume_at = RESUME_AT,
          finish_tick = tick,
          item = snapshot(item_stats()),
          fluid = snapshot(game.forces.player.get_fluid_production_statistics('nauvis')),
        }),
        false
      )
      script.finish_test(true)
    end
  end
end)
