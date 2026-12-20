//! Server-side blocks, items, and entities for TaCZ props: `target`, `statue`,
//! `gun_pegboard`, `glow_gun_pegboard`, `gun_display_case`, and `target_minecart`.

use mod_api::{
    BlockPart, BlockPos, BlockState, BlockUpdateFlags, Compound, Direction, EntitySpawn,
    ItemPart, LevelHost, LevelTicksHost, OnBlockPlacedByEvent, ServerHost, SpawnBody,
    StateForPlacementEvent, Tag, UpdateShapeEvent,
};

use crate::workbench::FACINGS;

pub const BLOCK_TARGET: &str = "tacz:target";
pub const BLOCK_STATUE: &str = "tacz:statue";
pub const BLOCK_GUN_PEGBOARD: &str = "tacz:gun_pegboard";
pub const BLOCK_GLOW_GUN_PEGBOARD: &str = "tacz:glow_gun_pegboard";
pub const BLOCK_GUN_DISPLAY_CASE: &str = "tacz:gun_display_case";

pub const ITEM_TARGET_MINECART: &str = "target_minecart";
pub const ENTITY_TARGET_MINECART: &str = "target_minecart";
pub const ENTITY_TARGET_MINECART_ID: &str = "tacz:target_minecart";

/// `TargetMinecart.getMaxCartSpeedOnRail()` in the original JAR bytecode (`0.2f`).
pub const TARGET_MINECART_MAX_RAIL_SPEED: f32 = 0.2;
/// `TargetMinecart.canBeRidden()` in the original JAR bytecode (`false`).
pub const TARGET_MINECART_CAN_BE_RIDDEN: bool = false;

/// Mirrors `TargetMinecart.isInvulnerableTo(DamageSource)`: immune to explosions.
#[inline]
pub const fn target_minecart_is_invulnerable_to(is_explosion: bool) -> bool {
    is_explosion
}

pub const PROP_BLOCKS: [&str; 5] = [
    BLOCK_TARGET,
    BLOCK_STATUE,
    BLOCK_GUN_PEGBOARD,
    BLOCK_GLOW_GUN_PEGBOARD,
    BLOCK_GUN_DISPLAY_CASE,
];

/// Parses `facing=<dir>` index into `FACINGS` (`south`, `west`, `north`, `east`).
pub fn parse_facing(state: &str) -> usize {
    let rest = state.split_once('[').map(|(_, r)| r).unwrap_or("");
    FACINGS
        .iter()
        .position(|f| rest.contains(&format!("facing={f}")))
        .unwrap_or(2)
}

/// Parses `part=main|other` (returns `true` for `main` or missing property).
pub fn parse_is_main(state: &str) -> bool {
    let rest = state.split_once('[').map(|(_, r)| r).unwrap_or("");
    !rest.contains("part=other")
}

/// Parses a boolean blockstate property (`prop=true`).
pub fn parse_bool_prop(state: &str, prop: &str) -> bool {
    let rest = state.split_once('[').map(|(_, r)| r).unwrap_or("");
    rest.contains(&format!("{prop}=true"))
}

/// Parses `(is_glow, facing, dyed)` for a pegboard state string.
pub fn parse_pegboard(state: &str) -> Option<(bool, usize, bool)> {
    let block = state.split('[').next()?;
    let glow = match block {
        BLOCK_GUN_PEGBOARD => false,
        BLOCK_GLOW_GUN_PEGBOARD => true,
        _ => return None,
    };
    Some((glow, parse_facing(state), parse_bool_prop(state, "dyed")))
}

/// Pegboard shape matching `com.tacz.guns.block.PegboardShape`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PegboardShape {
    #[default]
    Straight,
    CornerLeft,
    CornerRight,
}

impl PegboardShape {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Straight => "straight",
            Self::CornerLeft => "corner_left",
            Self::CornerRight => "corner_right",
        }
    }

    pub fn parse(state: &str) -> Self {
        let rest = state.split_once('[').map(|(_, r)| r).unwrap_or("");
        if rest.contains("shape=corner_left") {
            Self::CornerLeft
        } else if rest.contains("shape=corner_right") {
            Self::CornerRight
        } else {
            Self::Straight
        }
    }

    /// Returns the facing index of the corner panel (`FACINGS = ["south", "west", "north", "east"]`),
    /// matching `PegboardShape.getCornerFacing(Direction)` (`counterClockWise` / `clockWise`).
    pub fn corner_facing(self, facing: usize) -> usize {
        let f = facing % 4;
        match self {
            Self::Straight => f,
            // FACINGS order is clockwise: south(0) -> west(1) -> north(2) -> east(3).
            Self::CornerLeft => (f + 3) % 4,
            Self::CornerRight => (f + 1) % 4,
        }
    }
}

/// Slot geometry constants from `GunPegboardSlotHelper` / `GunDisplayCaseSlotHelper` bytecode.
pub const PANEL_THICKNESS: f64 = 0.1875;
pub const SLOT_LINE_OFFSET: f64 = 0.1915;
pub const SLOT_LINE_DEPTH: f64 = 0.0125;
pub const DISPLAY_CASE_SLOTS: usize = 16;
pub const PEGBOARD_SLOTS: usize = 32;

/// Returns `true` when the pegboard shape has a secondary corner panel (`16..32`).
pub const fn pegboard_has_corner(shape: PegboardShape) -> bool {
    !matches!(shape, PegboardShape::Straight)
}

/// Returns the facing index for pegboard slot `slot` (`0..16` front, `16..32` corner).
pub fn pegboard_slot_facing(facing: usize, shape: PegboardShape, slot: usize) -> usize {
    if slot >= 16 && pegboard_has_corner(shape) {
        shape.corner_facing(facing)
    } else {
        facing % 4
    }
}

/// Mirrors `GunPegboardSlotHelper.isSlotActive(BlockState, int)` from the JAR bytecode.
pub fn pegboard_is_slot_active(shape: PegboardShape, slot: usize) -> bool {
    if slot >= PEGBOARD_SLOTS {
        return false;
    }
    let is_corner = slot >= 16;
    if !pegboard_has_corner(shape) {
        return !is_corner;
    }
    let col = slot % 4;
    let is_left = matches!(shape, PegboardShape::CornerLeft);
    let blocked_col = if is_left == is_corner { 0 } else { 3 };
    col != blocked_col
}

/// Computes local horizontal coordinate `u in [0, 1]` and vertical `v in [0, 1]` on a block face
/// given its `FACINGS` index (`south=0, west=1, north=2, east=3`).
fn face_uv(facing: usize, local: [f64; 3]) -> (f64, f64, f64) {
    let [lx, ly, lz] = local;
    let (u, depth) = match facing % 4 {
        0 => (1.0 - lx, lz),       // south (+Z)
        1 => (1.0 - lz, 1.0 - lx), // west (-X)
        2 => (lx, 1.0 - lz),       // north (-Z)
        _ => (lz, lx),             // east (+X)
    };
    (u.clamp(0.0, 0.9999), ly.clamp(0.0, 0.9999), depth)
}

/// Mirrors `GunDisplayCaseSlotHelper.getSlot` (4x4 grid, slots `0..16`).
pub fn display_case_get_slot(facing: usize, local: [f64; 3]) -> usize {
    let (u, v, _) = face_uv(facing, local);
    let col = (u * 4.0).floor().clamp(0.0, 3.0) as usize;
    let row = ((1.0 - v) * 4.0).floor().clamp(0.0, 3.0) as usize;
    row * 4 + col
}

/// Mirrors `GunDisplayCaseSlotHelper.getSlotAabb` returning `[min_x, min_y, min_z, max_x, max_y, max_z]`.
pub fn display_case_slot_aabb(pos: [i32; 3], facing: usize, slot: usize) -> [f64; 6] {
    let slot = slot.min(DISPLAY_CASE_SLOTS - 1);
    let col = (slot % 4) as f64;
    let row = (slot / 4) as f64;
    let u0 = col * 0.25;
    let u1 = u0 + 0.25;
    let y1 = 1.0 - row * 0.25;
    let y0 = y1 - 0.25;
    let d0 = SLOT_LINE_OFFSET;
    let d1 = SLOT_LINE_OFFSET + SLOT_LINE_DEPTH;
    let (x0, z0, x1, z1) = match facing % 4 {
        0 => (1.0 - u1, d0, 1.0 - u0, d1),
        1 => (1.0 - d1, 1.0 - u1, 1.0 - d0, 1.0 - u0),
        2 => (u0, 1.0 - d1, u1, 1.0 - d0),
        _ => (d0, u0, d1, u1),
    };
    let [bx, by, bz] = [f64::from(pos[0]), f64::from(pos[1]), f64::from(pos[2])];
    [bx + x0, by + y0, bz + z0, bx + x1, by + y1, bz + z1]
}

/// Mirrors `GunPegboardSlotHelper.getSlot` (4x4 main face `0..16`, corner face `16..32`).
pub fn pegboard_get_slot(facing: usize, shape: PegboardShape, local: [f64; 3]) -> Option<usize> {
    let (u, v, depth) = face_uv(facing, local);
    if depth <= PANEL_THICKNESS + 0.05 {
        let col = (u * 4.0).floor().clamp(0.0, 3.0) as usize;
        let row = ((1.0 - v) * 4.0).floor().clamp(0.0, 3.0) as usize;
        let slot = row * 4 + col;
        if pegboard_is_slot_active(shape, slot) {
            return Some(slot);
        }
    }
    if pegboard_has_corner(shape) {
        let cf = shape.corner_facing(facing);
        let (cu, cv, cdepth) = face_uv(cf, local);
        if cdepth <= PANEL_THICKNESS + 0.05 {
            let col = (cu * 4.0).floor().clamp(0.0, 3.0) as usize;
            let row = ((1.0 - cv) * 4.0).floor().clamp(0.0, 3.0) as usize;
            let slot = 16 + row * 4 + col;
            if pegboard_is_slot_active(shape, slot) {
                return Some(slot);
            }
        }
    }
    None
}

/// Mirrors `GunPegboardSlotHelper.getSlotAabb`.
pub fn pegboard_slot_aabb(pos: [i32; 3], facing: usize, shape: PegboardShape, slot: usize) -> [f64; 6] {
    let sf = pegboard_slot_facing(facing, shape, slot);
    display_case_slot_aabb(pos, sf, slot % 16)
}

/// `GunDisplayCaseBlock.java:56-57`: max BFS group size and block update flags (`18`).
pub const GUN_DISPLAY_CASE_MAX_GROUP_TOGGLE: usize = 512;
pub const GUN_DISPLAY_CASE_LOCK_UPDATE_FLAGS: i32 = 18;

/// BFS flood-fill collecting connected display cases sharing the same facing, capped at
/// [`GUN_DISPLAY_CASE_MAX_GROUP_TOGGLE`] (`GunDisplayCaseBlock.java:320-338`).
pub fn collect_connected_display_cases(
    start: [i32; 3],
    neighbors: impl Fn([i32; 3]) -> Vec<[i32; 3]>,
) -> Vec<[i32; 3]> {
    let mut queue = std::collections::VecDeque::from([start]);
    let mut visited = std::collections::HashSet::new();
    let mut out = Vec::new();
    while let Some(pos) = queue.pop_front() {
        if visited.len() >= GUN_DISPLAY_CASE_MAX_GROUP_TOGGLE {
            break;
        }
        if visited.insert(pos) {
            out.push(pos);
            for next in neighbors(pos) {
                if !visited.contains(&next) {
                    queue.push_back(next);
                }
            }
        }
    }
    out
}

/// Parses `(facing, locked, open)` for a display case state string.
pub fn parse_display_case(state: &str) -> Option<(usize, bool, bool)> {
    let block = state.split('[').next()?;
    if block != BLOCK_GUN_DISPLAY_CASE {
        return None;
    }
    Some((
        parse_facing(state),
        parse_bool_prop(state, "locked"),
        parse_bool_prop(state, "open"),
    ))
}

/// Maps vanilla `yaw` (deg) to facing index facing *towards* the placer.
fn facing_towards_placer(yaw: f32) -> usize {
    let looking = ((yaw / 90.0).round() as i32).rem_euclid(4) as usize;
    (looking + 2) % 4
}

/// All 16 vanilla dye item IDs with their `DyeColor` `0xRRGGBB` values.
pub const DYE_COLORS: [(&str, u32); 16] = [
    ("minecraft:white_dye", 0xF9FFFE),
    ("minecraft:orange_dye", 0xF9801D),
    ("minecraft:magenta_dye", 0xC74EBD),
    ("minecraft:light_blue_dye", 0x3AB3DA),
    ("minecraft:yellow_dye", 0xFED83D),
    ("minecraft:lime_dye", 0x80C71F),
    ("minecraft:pink_dye", 0xF38BAA),
    ("minecraft:gray_dye", 0x474F52),
    ("minecraft:light_gray_dye", 0x9D9D97),
    ("minecraft:cyan_dye", 0x169C9C),
    ("minecraft:purple_dye", 0x8932B8),
    ("minecraft:blue_dye", 0x3C44AA),
    ("minecraft:brown_dye", 0x835432),
    ("minecraft:green_dye", 0x5E7C16),
    ("minecraft:red_dye", 0xB02E26),
    ("minecraft:black_dye", 0x1D1D21),
];

/// Maps vanilla dye item IDs to `0xRRGGBB` colors matching `DyeColor`.
pub fn dye_color_rgb(item_id: &str) -> Option<u32> {
    DYE_COLORS.iter().find(|(id, _)| *id == item_id).map(|(_, rgb)| *rgb)
}

/// Reads optional `Color` (`0xRRGGBB`) from a pegboard block entity NBT compound.
pub fn read_pegboard_color(nbt: &Compound) -> Option<u32> {
    match nbt.get(&"Color".into()) {
        Some(Tag::Int(c)) => Some((*c as u32) & 0xFF_FFFF),
        _ => None,
    }
}

/// Reads optional stored gun id (`DisplayedGunId`) from a display case / pegboard NBT compound.
pub fn read_displayed_gun_id(nbt: &Compound) -> Option<String> {
    match nbt.get(&"DisplayedGunId".into()) {
        Some(Tag::String(s)) => {
            let v = s.to_string_lossy().to_owned();
            (!v.is_empty()).then_some(v)
        }
        _ => None,
    }
}

/// Reads optional serialized [`crate::gun_fsm::item_state::GunItemState`] JSON from block entity NBT.
pub fn read_displayed_gun_state(nbt: &Compound) -> Option<String> {
    match nbt.get(&"DisplayedGunState".into()) {
        Some(Tag::String(s)) => {
            let v = s.to_string_lossy().to_owned();
            (!v.is_empty()).then_some(v)
        }
        _ => None,
    }
}

/// Writes or clears displayed gun id and serialized state on a block entity NBT compound.
pub fn write_displayed_gun(nbt: &mut Compound, gun_id: Option<&str>) {
    match gun_id {
        Some(id) => {
            nbt.insert("DisplayedGunId".into(), Tag::String(id.into()));
        }
        None => {
            nbt.insert("DisplayedGunId".into(), Tag::String("".into()));
            nbt.insert("DisplayedGunState".into(), Tag::String("".into()));
        }
    }
}

/// Mod-tracked `tacz:target_minecart` fallback used when the engine does not expose
/// `declare_general_entity` entries in `minecraft:entity_type`.
#[derive(Clone, Copy, Debug)]
pub struct TrackedCart {
    pub id: i64,
    pub level: mod_api::LevelRef,
    pub pos: [f64; 3],
    pub yaw: f32,
}

/// Computes redstone power output (`1..=15`) matching `TargetBlock.java:83-105`.
/// `direction` uses standard face order (`0=down, 1=up, 2=north, 3=south, 4=west, 5=east`).
pub fn target_redstone_strength(hit: [f64; 3], direction: u8, is_upper: bool) -> i32 {
    if !is_upper {
        return 1;
    }
    let frac = |v: f64| v - v.floor();
    let d0 = (frac(hit[0]) - 0.5).abs();
    let d1 = (frac(hit[1]) - 0.32).abs();
    let d2 = (frac(hit[2]) - 0.5).abs();
    let d3 = match direction {
        0 | 1 => d0.max(d2),
        2 | 3 => d0.max(d1),
        _ => d1.max(d2),
    };
    let d4 = ((0.25 - d3) / 0.25).clamp(0.0, 1.0);
    (15.0 * d4).ceil().max(1.0) as i32
}

/// Single-block directional placement (`target`).
#[derive(Clone)]
pub struct FacingPropBlock;

#[mod_api::horizon_part]
impl BlockPart for FacingPropBlock {
    fn state_for_placement(
        &self,
        level: &dyn LevelHost,
        event: &mut StateForPlacementEvent<'_>,
    ) -> Option<Option<BlockState>> {
        let name = level.state_string(event.state)?;
        let base = name.split('[').next()?;
        // Match `TargetBlock.java:185`: `context.getHorizontalDirection()` (faces away from placer).
        let facing_idx = ((crate::workbench::placement_yaw(event.context) / 90.0).round() as i32)
            .rem_euclid(4) as usize;
        let facing = FACINGS[facing_idx];
        level.block_state_id(&format!("{base}[facing={facing}]")).map(Some)
    }
}

/// Two-block-tall directional statue (`tacz:statue`).
#[derive(Clone)]
pub struct StatueBlock;

fn replaceable(state: &str) -> bool {
    let name = state.split('[').next().unwrap_or_default();
    ["air", "cave_air", "water", "lava", "short_grass", "tall_grass", "fern", "snow", "dead_bush"]
        .iter()
        .any(|b| name.strip_prefix("minecraft:") == Some(*b))
}

#[mod_api::horizon_part]
impl BlockPart for StatueBlock {
    fn state_for_placement(
        &self,
        level: &dyn LevelHost,
        event: &mut StateForPlacementEvent<'_>,
    ) -> Option<Option<BlockState>> {
        let at: BlockPos = event.context.pos;
        let above = [at.x, at.y + 1, at.z];
        if !level
            .block_state(above)
            .and_then(|s| level.state_string(s))
            .is_some_and(|n| replaceable(&n))
        {
            return Some(None);
        }
        let facing = FACINGS[facing_towards_placer(crate::workbench::placement_yaw(event.context))];
        level
            .block_state_id(&format!("{BLOCK_STATUE}[facing={facing},part=main]"))
            .map(Some)
    }

    fn update_shape(
        &self,
        level: &mut dyn LevelTicksHost,
        event: &mut UpdateShapeEvent,
    ) -> Option<BlockState> {
        let name = level.state_string(event.state)?;
        if !name.starts_with(BLOCK_STATUE) {
            return None;
        }
        let main = parse_is_main(&name);
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        let partner = if main {
            [pos[0], pos[1] + 1, pos[2]]
        } else {
            [pos[0], pos[1] - 1, pos[2]]
        };
        let _: Direction = event.direction;
        if [event.neighbour_pos.x, event.neighbour_pos.y, event.neighbour_pos.z] != partner {
            return None;
        }
        let ok = level
            .state_string(event.neighbour)
            .is_some_and(|n| n.starts_with(BLOCK_STATUE) && parse_is_main(&n) != main);
        if ok { None } else { level.block_state_id("minecraft:air") }
    }
}

#[mod_api::horizon_part]
impl ItemPart for StatueBlock {
    fn on_block_placed_by(&self, host: &mut dyn ServerHost, event: &mut OnBlockPlacedByEvent<'_>) {
        let Some(name) = host.block_state_string(event.state) else { return };
        if !name.starts_with(BLOCK_STATUE) || !parse_is_main(&name) {
            return;
        }
        let facing = FACINGS[parse_facing(&name)];
        let above = [event.pos[0], event.pos[1] + 1, event.pos[2]];
        if let Some(state) = host.block_state_id(&format!("{BLOCK_STATUE}[facing={facing},part=other]"))
            && let Some(level) = event.placer.and_then(|p| p.entity().level(host))
        {
            let _ = level.set_block(
                host,
                above,
                state,
                BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS,
            );
        }
    }
}

/// Wall-mountable gun pegboard (`gun_pegboard` and `glow_gun_pegboard`).
#[derive(Clone)]
pub struct PegboardBlock;

#[mod_api::horizon_part]
impl BlockPart for PegboardBlock {
    fn state_for_placement(
        &self,
        level: &dyn LevelHost,
        event: &mut StateForPlacementEvent<'_>,
    ) -> Option<Option<BlockState>> {
        let name = level.state_string(event.state)?;
        let base = name.split('[').next()?;
        let facing = FACINGS[facing_towards_placer(crate::workbench::placement_yaw(event.context))];
        level
            .block_state_id(&format!("{base}[facing={facing},dyed=false]"))
            .map(Some)
    }
}

/// Display case block (`gun_display_case`) with `facing`, `locked`, and `open` properties.
#[derive(Clone)]
pub struct DisplayCaseBlock;

#[mod_api::horizon_part]
impl BlockPart for DisplayCaseBlock {
    fn state_for_placement(
        &self,
        level: &dyn LevelHost,
        event: &mut StateForPlacementEvent<'_>,
    ) -> Option<Option<BlockState>> {
        let facing = FACINGS[facing_towards_placer(crate::workbench::placement_yaw(event.context))];
        level
            .block_state_id(&format!(
                "{BLOCK_GUN_DISPLAY_CASE}[facing={facing},locked=false,open=false]"
            ))
            .map(Some)
    }
}

/// Spawns a `tacz:target_minecart` general entity at `pos` facing `yaw` degrees.
pub fn spawn_target_minecart(
    host: &mut dyn ServerHost,
    level: mod_api::LevelRef,
    pos: [f64; 3],
    yaw: f32,
) -> bool {
    let mut spawn = EntitySpawn::new(SpawnBody::General);
    spawn.rotation = Some([yaw, 0.0]);
    level
        .spawn_entity(host, ENTITY_TARGET_MINECART_ID, pos, &spawn)
        .is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_prop_blockstates_and_dye_colors() {
        assert_eq!(parse_facing("tacz:target[facing=west]"), 1);
        assert!(parse_is_main("tacz:statue[facing=north,part=main]"));
        assert!(!parse_is_main("tacz:statue[facing=north,part=other]"));
        assert_eq!(
            parse_pegboard("tacz:glow_gun_pegboard[facing=east,dyed=true]"),
            Some((true, 3, true))
        );
        assert_eq!(
            parse_display_case("tacz:gun_display_case[facing=south,locked=true,open=false]"),
            Some((0, true, false))
        );
        assert_eq!(dye_color_rgb("minecraft:red_dye"), Some(0xB02E26));
        assert_eq!(dye_color_rgb("minecraft:stick"), None);
    }

    #[test]
    fn pegboard_shape_and_slot_helpers_match_jar_rules() {
        assert_eq!(PegboardShape::parse("tacz:gun_pegboard[facing=north,shape=straight]"), PegboardShape::Straight);
        assert_eq!(PegboardShape::parse("tacz:gun_pegboard[facing=north,shape=corner_left]"), PegboardShape::CornerLeft);
        assert_eq!(PegboardShape::parse("tacz:gun_pegboard[facing=north,shape=corner_right]"), PegboardShape::CornerRight);

        // North(2) -> CornerLeft(CCW)=West(1), CornerRight(CW)=East(3)
        assert_eq!(PegboardShape::CornerLeft.corner_facing(2), 1);
        assert_eq!(PegboardShape::CornerRight.corner_facing(2), 3);

        // Straight only allows 0..16.
        assert!(pegboard_is_slot_active(PegboardShape::Straight, 0));
        assert!(!pegboard_is_slot_active(PegboardShape::Straight, 16));

        // CornerLeft disables column 3 on front (0..16) and column 0 on corner (16..32).
        assert!(pegboard_is_slot_active(PegboardShape::CornerLeft, 0));
        assert!(!pegboard_is_slot_active(PegboardShape::CornerLeft, 3));
        assert!(!pegboard_is_slot_active(PegboardShape::CornerLeft, 16));
        assert!(pegboard_is_slot_active(PegboardShape::CornerLeft, 19));

        // Display case 4x4 grid & slot AABB bounds.
        let slot = display_case_get_slot(2, [0.1, 0.9, 0.1]);
        assert_eq!(slot, 0);
        let aabb = display_case_slot_aabb([10, 64, 20], 2, slot);
        assert!(aabb[0] >= 10.0 && aabb[3] <= 11.0);
        assert!(aabb[1] >= 64.0 && aabb[4] <= 65.0);
        assert!(aabb[2] >= 20.0 && aabb[5] <= 21.0);
        assert!(pegboard_get_slot(2, PegboardShape::Straight, [0.6, 0.9, 0.9]).is_some());
        assert!((TARGET_MINECART_MAX_RAIL_SPEED - 0.2).abs() < 1e-6);
        assert!(!TARGET_MINECART_CAN_BE_RIDDEN);
        assert!(target_minecart_is_invulnerable_to(true));
        assert!(!target_minecart_is_invulnerable_to(false));

        // Match `TargetBlock.java:83-105`.
        assert_eq!(target_redstone_strength([0.5, 0.32, 0.5], 2, false), 1);
        assert_eq!(target_redstone_strength([0.5, 0.32, 0.5], 2, true), 15);
        assert_eq!(target_redstone_strength([0.9, 0.9, 0.5], 2, true), 1);
    }
}
