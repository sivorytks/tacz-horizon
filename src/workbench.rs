//! Server side of the workbench blocks, as TaCZ's `GunSmithTableBlock` A, B and C (GPL-3.0):
//! they face the placer, two of them take a second block, and the halves go together.

use mod_api::{
    BlockPart, BlockPos, BlockState, BlockUpdateFlags, Direction, ItemPart, LevelHost, LevelTicksHost,
    OnBlockPlacedByEvent, ServerHost, StateForPlacementEvent, UpdateShapeEvent,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Single,
    /// The second block lies the way the bench faces.
    Wide,
    /// The second block is above.
    Tall,
}

pub const BENCHES: [(&str, Layout); 3] = [
    ("tacz:gun_smith_table", Layout::Wide),
    ("tacz:ammo_workbench", Layout::Single),
    ("tacz:attachment_workbench", Layout::Tall),
];

/// `Direction.get2DDataValue` order: south, west, north, east.
pub const FACINGS: [&str; 4] = ["south", "west", "north", "east"];

/// The block, facing and whether this is the half that owns the model, of a bench's state name
/// (`tacz:gun_smith_table[facing=east,part=main]`).
pub fn parse(state: &str) -> Option<(usize, usize, bool)> {
    let (block, rest) = state.split_once('[').unwrap_or((state, ""));
    let bench = BENCHES.iter().position(|b| b.0 == block)?;
    let facing = FACINGS.iter().position(|f| rest.contains(&format!("facing={f}"))).unwrap_or(2);
    Some((bench, facing, !rest.contains("part=other")))
}

/// Where the other half of the block at `pos` is.
pub fn partner(pos: [i32; 3], layout: Layout, facing: usize, main: bool) -> Option<[i32; 3]> {
    let by: [i32; 3] = match layout {
        Layout::Single => return None,
        Layout::Tall => [0, 1, 0],
        Layout::Wide => [[0, 0, 1], [-1, 0, 0], [0, 0, -1], [1, 0, 0]][facing],
    };
    let sign = if main { 1 } else { -1 };
    Some(std::array::from_fn(|k| pos[k] + by[k] * sign))
}

fn state_name(bench: usize, facing: usize, main: bool) -> String {
    let part = if main { "main" } else { "other" };
    format!("{}[facing={},part={part}]", BENCHES[bench].0, FACINGS[facing])
}

/// Whether the second half may take this block's place.
fn replaceable(state: &str) -> bool {
    let name = state.split('[').next().unwrap_or_default();
    ["air", "cave_air", "water", "lava", "short_grass", "tall_grass", "fern", "snow", "dead_bush"]
        .iter()
        .any(|b| name.strip_prefix("minecraft:") == Some(*b))
}

/// Extracts horizontal facing yaw (degrees) from `PlacementContext::source` (Horizon SDK `c666da0+`).
pub fn placement_yaw(ctx: &mod_api::PlacementContext) -> f32 {
    match ctx.source {
        mod_api::PlacementSource::Player { yaw, .. } => yaw,
        mod_api::PlacementSource::Directional { direction } => match direction {
            mod_api::Direction::South => 0.0,
            mod_api::Direction::West => 90.0,
            mod_api::Direction::North => 180.0,
            mod_api::Direction::East => 270.0,
            _ => 0.0,
        },
        _ => 0.0,
    }
}

#[derive(Clone)]
pub struct BenchBlock;

#[mod_api::horizon_part]
impl BlockPart for BenchBlock {
    fn state_for_placement(&self, level: &dyn LevelHost, event: &mut StateForPlacementEvent<'_>) -> Option<Option<BlockState>> {
        let name = level.state_string(event.state)?;
        let (bench, ..) = parse(&name)?;
        let layout = BENCHES[bench].1;
        let looking = ((placement_yaw(event.context) / 90.0).round() as i32).rem_euclid(4) as usize;
        // Clockwise of the look for the wide bench, else towards the placer.
        let facing = match layout {
            Layout::Wide => (looking + 1) % 4,
            _ => (looking + 2) % 4,
        };
        let at: BlockPos = event.context.pos;
        if let Some(other) = partner([at.x, at.y, at.z], layout, facing, true)
            && !level.block_state(other).and_then(|s| level.state_string(s)).is_some_and(|n| replaceable(&n))
        {
            return Some(None);
        }
        level.block_state_id(&state_name(bench, facing, true)).map(Some)
    }

    fn update_shape(&self, level: &mut dyn LevelTicksHost, event: &mut UpdateShapeEvent) -> Option<BlockState> {
        let name = level.state_string(event.state)?;
        let (bench, facing, main) = parse(&name)?;
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        let other = partner(pos, BENCHES[bench].1, facing, main)?;
        let _: Direction = event.direction;
        let beside = [event.neighbour_pos.x, event.neighbour_pos.y, event.neighbour_pos.z];
        if beside != other {
            return None;
        }
        let still = level.state_string(event.neighbour).and_then(|n| parse(&n));
        if still.is_some_and(|(b, f, m)| b == bench && f == facing && m != main) {
            None
        } else {
            level.block_state_id("minecraft:air")
        }
    }
}

#[mod_api::horizon_part]
impl ItemPart for BenchBlock {
    fn on_block_placed_by(&self, host: &mut dyn ServerHost, event: &mut OnBlockPlacedByEvent<'_>) {
        let Some(name) = host.block_state_string(event.state) else { return };
        let Some((bench, facing, _)) = parse(&name) else { return };
        if let Some(other) = partner(event.pos, BENCHES[bench].1, facing, true)
            && let Some(state) = host.block_state_id(&state_name(bench, facing, false))
            && let Some(level) = event.placer.and_then(|p| p.entity().level(host))
        {
            let _ = level.set_block(host, other, state, BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS);
        }
    }
}
