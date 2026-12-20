//! Attachment refit, workbench crafting, and chunked gunpack synchronization packets.

use mod_api::PayloadCodec;

use crate::gunpack::net_cache::GunPackSyncChunk;

pub const ID_C2S_REFIT_GUN: &str = "tacz:c2s_refit_gun";
pub const ID_C2S_UNLOAD_ATTACHMENT: &str = "tacz:c2s_unload_attachment";
pub const ID_C2S_INSTALL_VIRTUAL_ATTACHMENT: &str = "tacz:c2s_install_virtual_attachment";
pub const ID_C2S_SET_ATTACHMENT_VARIANT: &str = "tacz:c2s_set_attachment_variant";
pub const ID_C2S_LASER_COLOR: &str = "tacz:c2s_laser_color";
pub const ID_C2S_CRAFT: &str = "tacz:c2s_craft";
pub const ID_C2S_STORAGE: &str = "tacz:c2s_storage";
pub const ID_C2S_SET_SLOT_ADAPTER: &str = "tacz:c2s_set_slot_adapter";

pub const ID_S2C_REFRESH_REFIT_SCREEN: &str = "tacz:s2c_refresh_refit_screen";
pub const ID_S2C_CRAFT: &str = "tacz:s2c_craft";
pub const ID_S2C_GUNPACK_SYNC_PART: &str = "tacz:s2c_gunpack_sync_part";
pub const ID_S2C_AMMO_STORAGE_CONTENTS: &str = "tacz:s2c_ammo_storage_contents";
pub const ID_S2C_GUN_UNLOAD: &str = "tacz:s2c_gun_unload";
pub const ID_S2C_LEVEL_UP: &str = "tacz:s2c_level_up";
pub const ID_S2C_SWAP_ITEM: &str = "tacz:s2c_swap_item";
pub const ID_S2C_UPDATE_ENTITY_DATA: &str = "tacz:s2c_update_entity_data";

// --- C2S Attachments & Workbench Crafting ---

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ClientMessageRefitGun {
    pub gun_slot: i32,
    pub attachment_slot: i32,
    pub attachment_type: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ClientMessageUnloadAttachment {
    pub gun_slot: i32,
    pub attachment_type: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ClientMessageInstallVirtualAttachment {
    pub gun_slot: i32,
    pub attachment_type: u8,
    pub attachment_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ClientMessageSetAttachmentVariant {
    pub gun_slot: i32,
    pub attachment_type: u8,
    pub variant_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct LaserColorEntry {
    pub attachment_type: u8,
    pub rgb: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ClientMessageLaserColor {
    pub gun_slot: i32,
    pub colors: Vec<LaserColorEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ClientMessageCraft {
    pub recipe_id: String,
    pub menu_id: i32,
}

/// One action on an ammo storage block (`storage::OP_*`).
#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ClientMessageStorage {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub op: i32,
    pub slot: i32,
    pub ammo_id: String,
}

// --- S2C GUI Refresh & Chunked GunPack Sync ---

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ClientMessageSetSlotAdapter {
    pub gun_slot: i32,
    pub attachment_type: u8,
    pub adapter_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct AmmoStorageEntry {
    pub ammo_id: String,
    pub count: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ServerMessageAmmoStorageContents {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub entries: Vec<AmmoStorageEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ServerMessageGunUnload {
    pub entity_id: i32,
    pub gun_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ServerMessageLevelUp {
    pub entity_id: i32,
    pub level: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ServerMessageSwapItem;

#[derive(Clone, Debug, PartialEq, PayloadCodec)]
pub struct ServerMessageUpdateEntityData {
    pub entity_id: i32,
    pub aiming: bool,
    pub aiming_progress: f32,
    pub reloading: bool,
    pub crawling: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ServerMessageRefreshRefitScreen;

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ServerMessageCraft {
    pub menu_id: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct GunPackSyncPart {
    pub transfer_id: i64,
    pub index: i32,
    pub total_chunks: i32,
    pub compressed_size: i32,
    pub uncompressed_size: i32,
    pub data: Vec<u8>,
}

impl From<GunPackSyncChunk> for GunPackSyncPart {
    fn from(chunk: GunPackSyncChunk) -> Self {
        Self {
            transfer_id: chunk.transfer_id as i64,
            index: chunk.index as i32,
            total_chunks: chunk.total_chunks as i32,
            compressed_size: chunk.compressed_size as i32,
            uncompressed_size: chunk.uncompressed_size as i32,
            data: chunk.data,
        }
    }
}

impl From<GunPackSyncPart> for GunPackSyncChunk {
    fn from(part: GunPackSyncPart) -> Self {
        Self {
            transfer_id: part.transfer_id as u64,
            index: part.index as u32,
            total_chunks: part.total_chunks as u32,
            compressed_size: part.compressed_size as u32,
            uncompressed_size: part.uncompressed_size as u32,
            data: part.data,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mod_api::{decode_payload, encode_payload};

    #[test]
    fn roundtrip_refit_craft_and_gunpack_sync_packets() {
        let refit = ClientMessageRefitGun {
            gun_slot: 0,
            attachment_slot: 9,
            attachment_type: 1,
        };
        let encoded = encode_payload(&refit, 1024).unwrap();
        assert_eq!(decode_payload::<ClientMessageRefitGun>(&encoded).unwrap(), refit);

        let craft = ClientMessageCraft {
            recipe_id: "tacz:gun/ak47".into(),
            menu_id: 5,
        };
        let encoded = encode_payload(&craft, 1024).unwrap();
        assert_eq!(decode_payload::<ClientMessageCraft>(&encoded).unwrap(), craft);

        let laser = ClientMessageLaserColor {
            gun_slot: 0,
            colors: vec![LaserColorEntry {
                attachment_type: 4,
                rgb: 0x00FF00,
            }],
        };
        let encoded = encode_payload(&laser, 1024).unwrap();
        assert_eq!(decode_payload::<ClientMessageLaserColor>(&encoded).unwrap(), laser);

        let chunk = GunPackSyncChunk {
            transfer_id: 77,
            index: 0,
            total_chunks: 1,
            compressed_size: 4,
            uncompressed_size: 12,
            data: vec![0x1f, 0x8b, 0x08, 0x00],
        };
        let part = GunPackSyncPart::from(chunk.clone());
        let encoded = encode_payload(&part, 4096).unwrap();
        let decoded: GunPackSyncPart = decode_payload(&encoded).unwrap();
        assert_eq!(decoded, part);
        assert_eq!(GunPackSyncChunk::from(decoded), chunk);

        let adapter = ClientMessageSetSlotAdapter {
            gun_slot: 0,
            attachment_type: 2,
            adapter_id: "tacz:picatinny".into(),
        };
        assert_eq!(
            decode_payload::<ClientMessageSetSlotAdapter>(&encode_payload(&adapter, 1024).unwrap()).unwrap(),
            adapter
        );
        let contents = ServerMessageAmmoStorageContents {
            x: 1,
            y: 64,
            z: -3,
            entries: vec![AmmoStorageEntry { ammo_id: "tacz:9mm".into(), count: 128 }],
        };
        assert_eq!(
            decode_payload::<ServerMessageAmmoStorageContents>(&encode_payload(&contents, 1024).unwrap()).unwrap(),
            contents
        );
        let ent = ServerMessageUpdateEntityData {
            entity_id: 42,
            aiming: true,
            aiming_progress: 0.75,
            reloading: false,
            crawling: true,
        };
        assert_eq!(
            decode_payload::<ServerMessageUpdateEntityData>(&encode_payload(&ent, 1024).unwrap()).unwrap(),
            ent
        );
        let unload = ServerMessageGunUnload { entity_id: 7, gun_id: "tacz:ak47".into() };
        assert_eq!(
            decode_payload::<ServerMessageGunUnload>(&encode_payload(&unload, 1024).unwrap()).unwrap(),
            unload
        );
        let lvl = ServerMessageLevelUp { entity_id: 7, level: 3 };
        assert_eq!(
            decode_payload::<ServerMessageLevelUp>(&encode_payload(&lvl, 1024).unwrap()).unwrap(),
            lvl
        );
        assert_eq!(
            decode_payload::<ServerMessageSwapItem>(&encode_payload(&ServerMessageSwapItem, 64).unwrap()).unwrap(),
            ServerMessageSwapItem
        );
        let virt = ClientMessageInstallVirtualAttachment {
            gun_slot: 0,
            attachment_type: 0,
            attachment_id: "tacz:scope_aug_builtin".into(),
        };
        assert_eq!(
            decode_payload::<ClientMessageInstallVirtualAttachment>(&encode_payload(&virt, 1024).unwrap()).unwrap(),
            virt
        );
        let var = ClientMessageSetAttachmentVariant {
            gun_slot: 0,
            attachment_type: 0,
            variant_id: "tacz:scope_vudu_display".into(),
        };
        assert_eq!(
            decode_payload::<ClientMessageSetAttachmentVariant>(&encode_payload(&var, 1024).unwrap()).unwrap(),
            var
        );
        let adapter = ClientMessageSetSlotAdapter {
            gun_slot: 0,
            attachment_type: 0,
            adapter_id: "tacz:riser_rail_unity".into(),
        };
        assert_eq!(
            decode_payload::<ClientMessageSetSlotAdapter>(&encode_payload(&adapter, 1024).unwrap()).unwrap(),
            adapter
        );
    }
}
