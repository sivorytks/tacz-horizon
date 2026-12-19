//! Base content registration for TaCZ items, workbench blocks, and projectile entities.

use mod_api::{BlockStateProperty, RenderShape};

use crate::client_render::slot_icon::SlotKind;
use mod_api::{
    Block, BlocksEvent, GeneralEntityCategory, GeneralSavePolicy, Item, ItemsEvent, Registrar,
};

/// Base item ID for all modern kinetic firearms (differentiated by item components).
pub const ITEM_MODERN_KINETIC_GUN: &str = "modern_kinetic_gun";

/// Base item ID for all ammunition types.
pub const ITEM_AMMO: &str = "ammo";

/// Base item ID for all gun attachments.
pub const ITEM_ATTACHMENT: &str = "attachment";

/// Workbench block IDs declared in `tacz_default_gun`.
pub const BLOCK_GUN_SMITH_TABLE: &str = "gun_smith_table";
pub const BLOCK_AMMO_WORKBENCH: &str = "ammo_workbench";
pub const BLOCK_ATTACHMENT_WORKBENCH: &str = "attachment_workbench";

/// General entity type path for kinetic bullets (`tacz:kinetic_bullet`).
pub const ENTITY_KINETIC_BULLET: &str = "kinetic_bullet";

/// Full namespaced entity ID for kinetic bullets.
pub const ENTITY_KINETIC_BULLET_ID: &str = "tacz:kinetic_bullet";

/// Initial wire payload version for `tacz:kinetic_bullet`.
pub const KINETIC_BULLET_PAYLOAD_VERSION: u16 = 1;

/// Hitbox dimensions and network tracking parameters matching TaCZ `EntityKineticBullet`.
pub const KINETIC_BULLET_WIDTH: f64 = 0.0625;
pub const KINETIC_BULLET_HEIGHT: f64 = 0.0625;
pub const KINETIC_BULLET_TRACKING_CHUNKS: i32 = 5;
pub const KINETIC_BULLET_UPDATE_INTERVAL: i32 = 5;

/// Creative tabs and the gunpack content pictured on each, as in TaCZ's `ModCreativeTabs`.
pub const TAB_ICONS: [(&str, SlotKind, &str); 15] = [
    ("ammo", SlotKind::Ammo, "tacz:762x39"),
    ("scope", SlotKind::Attachment, "tacz:scope_acog_ta31"),
    ("muzzle", SlotKind::Attachment, "tacz:muzzle_compensator_trident"),
    ("stock", SlotKind::Attachment, "tacz:stock_militech_b5"),
    ("grip", SlotKind::Attachment, "tacz:grip_magpul_afg_2"),
    ("extended_mag", SlotKind::Attachment, "tacz:extended_mag_3"),
    ("laser", SlotKind::Attachment, "tacz:laser_compact"),
    ("pistol", SlotKind::Gun, "tacz:glock_17"),
    ("sniper", SlotKind::Gun, "tacz:ai_awp"),
    ("dmr", SlotKind::Gun, "tacz:mk14"),
    ("rifle", SlotKind::Gun, "tacz:ak47"),
    ("shotgun", SlotKind::Gun, "tacz:db_short"),
    ("smg", SlotKind::Gun, "tacz:hk_mp5a5"),
    ("rpg", SlotKind::Gun, "tacz:rpg7"),
    ("mg", SlotKind::Gun, "tacz:m249"),
];

/// Declares the TaCZ workbench blocks (each automatically gets a matching block item).
pub fn declare_blocks(event: &mut BlocksEvent<'_>) {
    for block_id in [
        BLOCK_GUN_SMITH_TABLE,
        BLOCK_AMMO_WORKBENCH,
        BLOCK_ATTACHMENT_WORKBENCH,
    ] {
        // Drawn by the mod from the gunpack's model, so the block itself draws nothing and
        // hides no neighbour's face.
        let mut block = Block::new(block_id, "minecraft:crafting_table").with_item(true);
        let values = |v: &[&str]| BlockStateProperty::Enum { values: v.iter().map(|s| (*s).to_owned()).collect() };
        block.state_properties.insert("facing".into(), values(&["north", "south", "west", "east"]));
        block.state_properties.insert("part".into(), values(&["main", "other"]));
        block.default_state.insert("facing".into(), "north".into());
        block.default_state.insert("part".into(), "main".into());
        block.properties.render_shape = Some(RenderShape::Invisible);
        block.properties.occludes = Some(false);
        event.blocks.push(block);
    }
}

/// The ammo storage blocks, drawn from the original's models like the benches.
pub fn declare_storages(event: &mut BlocksEvent<'_>) {
    for (id, _) in crate::storage::STORAGES {
        let mut block = Block::new(id.trim_start_matches("tacz:"), "minecraft:crafting_table").with_item(true);
        let facing = crate::workbench::FACINGS.iter().map(|s| (*s).to_owned()).collect();
        block.state_properties.insert("facing".into(), BlockStateProperty::Enum { values: facing });
        block.default_state.insert("facing".into(), "north".into());
        block.properties.render_shape = Some(RenderShape::Invisible);
        block.properties.occludes = Some(false);
        event.blocks.push(block);
    }
}

/// Declares the core TaCZ items (`modern_kinetic_gun`, `ammo`, `attachment`).
pub fn declare_items(event: &mut ItemsEvent<'_>) {
    let mut gun = Item::default();
    gun.id = ITEM_MODERN_KINETIC_GUN.into();
    gun.template = "minecraft:stick".into();
    gun.max_stack_size = Some(1);
    event.items.push(gun);

    let mut ammo = Item::default();
    ammo.id = ITEM_AMMO.into();
    ammo.template = "minecraft:iron_nugget".into();
    ammo.max_stack_size = Some(64);
    event.items.push(ammo);

    let mut ammo_box = Item::default();
    ammo_box.id = "ammo_box".into();
    ammo_box.template = "minecraft:iron_ingot".into();
    ammo_box.max_stack_size = Some(1);
    event.items.push(ammo_box);

    let mut attachment = Item::default();
    attachment.id = ITEM_ATTACHMENT.into();
    attachment.template = "minecraft:iron_ingot".into();
    attachment.max_stack_size = Some(1);
    event.items.push(attachment);

    // Creative tab buttons: a tab icon is a bare item id, so each picture needs its own item.
    for (tab, ..) in TAB_ICONS {
        let mut icon = Item::default();
        icon.id = format!("icon_{tab}");
        icon.template = "minecraft:stick".into();
        icon.max_stack_size = Some(1);
        event.items.push(icon);
    }
}

/// Registers dynamic content in `Hooks::register`: `kinetic_bullet` general entity type.
pub fn register_content(registrar: &mut dyn Registrar) {
    let _ = registrar.declare_general_entity(
        ENTITY_KINETIC_BULLET,
        GeneralEntityCategory::Misc,
        KINETIC_BULLET_WIDTH,
        KINETIC_BULLET_HEIGHT,
        GeneralSavePolicy::NoSave,
        false,
        KINETIC_BULLET_TRACKING_CHUNKS,
        KINETIC_BULLET_UPDATE_INTERVAL,
        KINETIC_BULLET_PAYLOAD_VERSION,
        &[],
    );
    registrar.request_entity_tick_each(ENTITY_KINETIC_BULLET_ID);
}
