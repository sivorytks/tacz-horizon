//! Base content registration for TaCZ items, workbench blocks, and projectile entities.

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

/// Declares the TaCZ workbench blocks (each automatically gets a matching block item).
pub fn declare_blocks(event: &mut BlocksEvent<'_>) {
    for block_id in [
        BLOCK_GUN_SMITH_TABLE,
        BLOCK_AMMO_WORKBENCH,
        BLOCK_ATTACHMENT_WORKBENCH,
    ] {
        event
            .blocks
            .push(Block::new(block_id, "minecraft:crafting_table").with_item(true));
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

    let mut attachment = Item::default();
    attachment.id = ITEM_ATTACHMENT.into();
    attachment.template = "minecraft:iron_ingot".into();
    attachment.max_stack_size = Some(1);
    event.items.push(attachment);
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
