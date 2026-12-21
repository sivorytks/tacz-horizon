//! The refit screen (`Z`) and the workbench screens, laid out as TaCZ's `GunRefitScreen` and
//! `GunSmithTableScreen` (GPL-3.0), drawn over Horizon's own mod screen.

use std::path::Path;
use std::sync::Mutex;

use mod_api::{
    ClientHost, DrawContext, Hand, ItemKey, ItemStack, PayloadBytes, PayloadId,
    Scene, SceneTexturedQuad, SceneView, Text, encode_payload,
};

use super::gui_preview::{self, Preview};
use crate::client_render::ClientRenderState;
use crate::client_render::slot_icon::{
    SlotKind, ensure_atlas_sprites_indexed, ensure_slot_uploaded, resolve_slot_sprite,
    slot_texture_for,
};
use crate::gun_fsm::attachment_cache::AttachmentCacheProperty;
use crate::gun_fsm::item_state::{
    GunItemState, read_attachment_id_from_stack, write_ammo_id_to_stack, write_attachment_id_to_stack,
    write_gun_request,
};
use crate::gunpack::ResourceId;
use crate::gunpack::gun_data::FireMode;
use crate::gunpack::item_data::AttachmentType;
use crate::gunpack::jsonc::from_jsonc_str;
use crate::gunpack::recipes::{GunSmithTableRecipe, IngredientSpec};
use crate::gunpack::store::GunPackStore;
use crate::network::packets::{ClientMessagePlayerFireSelect, ID_C2S_FIRE_SELECT};
use crate::network::sync_packets::{
    ClientMessageCraft, ClientMessageInstallVirtualAttachment, ClientMessageLaserColor,
    ClientMessageRefitGun, ClientMessageSetAttachmentVariant, ClientMessageSetSlotAdapter,
    ClientMessageUnloadAttachment, ID_C2S_CRAFT, ID_C2S_INSTALL_VIRTUAL_ATTACHMENT,
    ID_C2S_LASER_COLOR, ID_C2S_REFIT_GUN, ID_C2S_SET_ATTACHMENT_VARIANT,
    ID_C2S_SET_SLOT_ADAPTER, ID_C2S_UNLOAD_ATTACHMENT, LaserColorEntry,
};
use crate::workshop::{ATTACHMENT_TYPES, fits, ingredient_matches, representative_item};

#[derive(Clone, PartialEq)]
pub enum Screen {
    Refit,
    /// The workbench block's id (`tacz:gun_smith_table`).
    SmithTable(String),
}

/// Item keys the screens build their icons from.
#[derive(Clone, Copy)]
pub struct Keys {
    pub gun: ItemKey,
    pub ammo: ItemKey,
    pub attachment: ItemKey,
}

struct Tab {
    id: String,
    name_key: String,
    /// Kind and id of the icon, or a plain item id.
    icon: (String, String),
}

#[derive(Default)]
struct PackInfo {
    name: String,
    version: String,
    license: String,
    authors: String,
    date: String,
}

#[derive(Default)]
struct Smith {
    tabs: Vec<Tab>,
    tab: usize,
    tab_page: usize,
    page: usize,
    selected: Option<ResourceId>,
    scale: f32,
    by_hand: bool,
    pack: PackInfo,
}

struct State {
    screen: Screen,
    /// GUI size seen by the last draw; click hooks are not told it.
    size: [f32; 2],
    smith: Option<Smith>,
    /// Refit: the slot being looked at, the one before it and when it changed.
    slot: Option<AttachmentType>,
    old_slot: Option<AttachmentType>,
    changed_ms: i64,
    page: usize,
    show_stats: bool,
    /// How far the gun has moved to the refit view, 0 to 1, and when that was last advanced.
    opening: f32,
    ticked_ms: i64,
}

static STATE: Mutex<State> = Mutex::new(State {
    screen: Screen::Refit,
    size: [0.0; 2],
    smith: None,
    slot: None,
    old_slot: None,
    changed_ms: 0,
    page: 0,
    show_stats: false,
    opening: 0.0,
    ticked_ms: 0,
});

/// TaCZ's `REFIT_SCREEN_TRANSFORM_TIMES`.
const TRANSFORM_MS: f32 = 250.0;
/// Converts `(r, g, b)` (`0..=255`) into `(h, s, v)` in `[0.0, 1.0]`, matching
/// `java.awt.Color.RGBtoHSB` (`HSVSliderGroup.java:28`).
pub fn rgb_to_hsv(rgb: u32) -> (f32, f32, f32) {
    let r = ((rgb >> 16) & 0xFF) as f32 / 255.0;
    let g = ((rgb >> 8) & 0xFF) as f32 / 255.0;
    let b = (rgb & 0xFF) as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let s = if max <= 1e-6 { 0.0 } else { delta / max };
    let h = if delta <= 1e-6 {
        0.0
    } else if (max - r).abs() < 1e-6 {
        ((g - b) / delta).rem_euclid(6.0) / 6.0
    } else if (max - g).abs() < 1e-6 {
        ((b - r) / delta + 2.0) / 6.0
    } else {
        ((r - g) / delta + 4.0) / 6.0
    };
    (h.clamp(0.0, 1.0), s.clamp(0.0, 1.0), max.clamp(0.0, 1.0))
}

/// Converts `(h, s, v)` in `[0.0, 1.0]` into `0xRRGGBB`, matching
/// `java.awt.Color.HSBtoRGB` (`HSVSliderGroup.java:44`).
pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> u32 {
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    if s <= 1e-6 {
        let c = (v * 255.0 + 0.5) as u32;
        return (c << 16) | (c << 8) | c;
    }
    let sector = (h.rem_euclid(1.0)) * 6.0;
    let f = sector.fract();
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    let (r, g, b) = match sector.floor() as u32 % 6 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    (((r * 255.0 + 0.5) as u32) << 16)
        | (((g * 255.0 + 0.5) as u32) << 8)
        | ((b * 255.0 + 0.5) as u32)
}

const SLOT: f32 = 18.0;
const PER_PAGE: usize = 8;

/// Where the refit camera is: how far from the normal pose, between which two slot views.
pub struct RefitCamera {
    pub weight: f32,
    pub from: Option<AttachmentType>,
    pub to: Option<AttachmentType>,
    pub progress: f32,
}

/// Advances the opening animation; `open` says whether the refit screen is up this frame.
pub fn refit_camera(open: bool, now_ms: i64) -> Option<RefitCamera> {
    let mut s = STATE.lock().ok()?;
    let open = open && s.screen == Screen::Refit;
    let step = if s.ticked_ms == 0 {
        0.0
    } else {
        (now_ms - s.ticked_ms).clamp(0, 100) as f32 / TRANSFORM_MS
    };
    s.ticked_ms = now_ms;
    s.opening = (s.opening + if open { step } else { -step }).clamp(0.0, 1.0);
    // Match `FirstPersonRenderGunEvent.java:211`: `Easing.easeOutCubic` for refit camera transition.
    let ease_out_cubic = |t: f32| {
        let u = 1.0 - t.clamp(0.0, 1.0);
        1.0 - u * u * u
    };
    // Match `RefitTransform.java:51-64`: only advance slot-to-slot transform while fully open.
    let raw_slot_t = if s.opening >= 1.0 - 1e-4 {
        ((now_ms - s.changed_ms).clamp(0, TRANSFORM_MS as i64) as f32 / TRANSFORM_MS).clamp(0.0, 1.0)
    } else {
        1.0
    };
    (s.opening > 0.0).then(|| RefitCamera {
        weight: ease_out_cubic(s.opening),
        from: s.old_slot,
        to: s.slot,
        progress: ease_out_cubic(raw_slot_t),
    })
}

const TEXTURES: [(&str, &str); 6] = [
    ("table", "gun_smith_table"),
    ("side", "gun_smith_table_side"),
    ("slot", "refit_slot"),
    ("icons", "refit_slot_icons"),
    ("page", "refit_turn_page"),
    ("unload", "refit_unload"),
];

fn ui_sprite(cr: &ClientRenderState, name: &str) -> String {
    if let Some((_, file)) = TEXTURES.iter().find(|(n, _)| *n == name)
        && let Some((atlas_sprite, _, _)) = cr.ui_atlas_sprite(&format!("gui/{file}"))
    {
        return atlas_sprite.to_owned();
    }
    format!("tacz:ui/{name}")
}

/// Uploads the original's GUI pictures into dynamic memory only when missing from the static
/// `tacz:ui` atlas (falls back to bundled mod `ClientResources` if absent from the gunpack).
fn upload_textures(host: &mut dyn ClientHost, cr: &mut ClientRenderState) {
    for (name, file) in TEXTURES {
        if cr.ui_atlas_sprite(&format!("gui/{file}")).is_some() {
            continue;
        }
        let sprite = format!("tacz:ui/{name}");
        if cr.uploaded_hud_textures.contains(&sprite) {
            continue;
        }
        let tex = ResourceId::parse(&format!("tacz:gui/{file}"))
            .ok()
            .and_then(|id| cr.assets.get_texture(&id).cloned())
            .or_else(|| {
                let ident = mod_api::Identifier::parse(&format!("tacz:textures/gui/{file}.png")).ok()?;
                let bytes = host.resource(mod_api::PackType::ClientResources, &ident)?;
                crate::client_render::display_data::DecodedTexture::decode_png(&bytes).ok()
            });
        let Some(tex) = tex else { continue };
        let Ok(ident) = mod_api::Identifier::parse(&sprite) else { continue };
        match host.create_dynamic_texture(&ident, tex.width, tex.height, &tex.rgba) {
            Ok(()) | Err(mod_api::DynamicTextureError::NameTaken) => {
                cr.uploaded_hud_textures.insert(sprite);
            }
            Err(e) => {
                // Said once; the screen falls back to plain panels and tries again.
                if cr.failed_hud_textures.insert(sprite.clone()) {
                    log::warn!("[tacz] GUI texture '{sprite}' upload failed: {e:?}");
                }
            }
        }
    }
}

/// Reads `rel` from any unpacked, `custom/`, raw root, or `.zip` gunpack and parses JSONC.
fn pack_json(tacz_dir: &Path, rel: &str) -> Option<serde_json::Value> {
    let bytes = crate::gunpack::loader::read_pack_resource(tacz_dir, rel)?;
    let text = std::str::from_utf8(&bytes).ok()?;
    from_jsonc_str(text).ok()
}

fn text_of(v: &serde_json::Value, key: &str) -> String {
    v.get(key).and_then(|v| v.as_str()).unwrap_or_default().to_owned()
}

fn extract_snbt_id(raw: &str, key: &str) -> Option<String> {
    let needle = format!("{key}:");
    let idx = raw.find(&needle)?;
    let rest = raw[idx + needle.len()..].trim_start();
    let quote = rest.chars().next().filter(|&c| c == '"' || c == '\'')?;
    let after = &rest[quote.len_utf8()..];
    let end = after.find(quote)?;
    Some(after[..end].to_owned())
}

fn parse_tab_icon(icon: &serde_json::Value) -> (String, String) {
    let keys = ["GunId", "AmmoId", "AttachmentId"];
    if let Some(nbt) = icon.get("nbt") {
        for k in keys {
            if let Some(id) = nbt.get(k).and_then(|v| v.as_str()) {
                return (k.to_owned(), id.to_owned());
            }
        }
    }
    if let Some(custom) = icon
        .get("components")
        .and_then(|c| c.get("minecraft:custom_data"))
    {
        if let Some(obj) = custom.as_object() {
            for k in keys {
                if let Some(id) = obj.get(k).and_then(|v| v.as_str()) {
                    return (k.to_owned(), id.to_owned());
                }
            }
        } else if let Some(raw) = custom.as_str() {
            for k in keys {
                if let Some(id) = extract_snbt_id(raw, k) {
                    return (k.to_owned(), id);
                }
            }
        }
    }
    let fallback = icon
        .get("item")
        .or_else(|| icon.get("id"))
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_owned();
    (String::new(), fallback)
}

fn read_tabs(tacz_dir: &Path, block: &str) -> Vec<Tab> {
    let Some((ns, path)) = block.split_once(':') else { return Vec::new() };
    let Some(data) = pack_json(tacz_dir, &format!("data/{ns}/data/blocks/{path}.json")) else {
        return Vec::new();
    };
    let tabs = data.get("tabs").and_then(|t| t.as_array()).cloned().unwrap_or_default();
    tabs.iter()
        .map(|t| {
            let icon = t.get("icon").cloned().unwrap_or_default();
            Tab { id: text_of(t, "id"), name_key: text_of(t, "name"), icon: parse_tab_icon(&icon) }
        })
        .collect()
}

fn read_pack_info(tacz_dir: &Path) -> PackInfo {
    let Some(v) = pack_json(tacz_dir, "assets/tacz/gunpack_info.json") else { return PackInfo::default() };
    let authors = v
        .get("authors")
        .and_then(|a| a.as_array())
        .map(|a| a.iter().filter_map(|n| n.as_str()).collect::<Vec<_>>().join(", "))
        .unwrap_or_default();
    PackInfo {
        name: text_of(&v, "name"),
        version: text_of(&v, "version"),
        license: text_of(&v, "license"),
        authors,
        date: text_of(&v, "date"),
    }
}

pub fn open(
    host: &mut dyn ClientHost,
    screen: Screen,
    store: &GunPackStore,
    keys: Keys,
    cr: &mut ClientRenderState,
) {
    let tacz_dir = host.instance_dir().join("tacz");
    cr.ensure_assets_loaded(&tacz_dir);
    ensure_atlas_sprites_indexed(host, store, cr);
    // Only a mutable host can upload fallback textures, so do it before the screen needs them.
    upload_textures(host, cr);
    let mut upload = |kind, key, write: &dyn Fn(&mut ItemStack)| {
        if let Some(mut stack) = ItemStack::new(key, 1) {
            write(&mut stack);
            ensure_slot_uploaded(host, kind, &stack, store, cr);
        }
    };
    for id in store.attachments_index.keys() {
        upload(SlotKind::Attachment, keys.attachment, &|s| write_attachment_id_to_stack(None, s, id));
    }
    if screen != Screen::Refit {
        for id in store.guns_index.keys() {
            upload(SlotKind::Gun, keys.gun, &|s| write_gun_request(None, s, id));
        }
        for id in store.ammo_index.keys() {
            upload(SlotKind::Ammo, keys.ammo, &|s| write_ammo_id_to_stack(None, s, id));
        }
    }
    if let Ok(mut s) = STATE.lock() {
        s.smith = match &screen {
            Screen::Refit => None,
            Screen::SmithTable(block) => Some(Smith {
                // TaCZ shows only the tabs that have something in them.
                tabs: read_tabs(&tacz_dir, block)
                    .into_iter()
                    .filter(|tab| store.recipes.values().any(|r| group_of(store, r) == tab.id))
                    .collect(),
                scale: 70.0,
                pack: read_pack_info(&tacz_dir),
                ..Smith::default()
            }),
        };
        s.screen = screen;
        s.slot = None;
        s.old_slot = None;
        s.page = 0;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        s.ticked_ms = now;
        s.changed_ms = now;
    }
    crate::client_render::storage_screen::close();
    let _ = host.mod_screen_open(crate::MOD_ID);
}

/// Client tick while one of our screens is up: keeps the previewed model's texture uploaded.
pub fn tick(host: &mut dyn ClientHost, store: &GunPackStore, cr: &mut ClientRenderState) {
    if host.mod_screen() != Some(crate::MOD_ID) {
        return;
    }
    let wanted = STATE.lock().ok().and_then(|mut s| {
        let smith = s.smith.as_mut()?;
        let list = listed(host, store, smith);
        if !smith.selected.as_ref().is_some_and(|id| list.contains(&id)) {
            smith.selected = list.first().map(|id| (*id).clone());
        }
        let result = &store.recipes.get(smith.selected.as_ref()?)?.result;
        Some((result.result_type.clone(), result.id.clone()?))
    });
    if let Some((kind, id)) = wanted {
        gui_preview::prepare(host, store, cr, &kind, &id);
    }
}

fn held(host: &dyn ClientHost, keys: Keys) -> Option<GunItemState> {
    let player = host.local_player()?;
    let stack = host.living(player.entity())?.hand_item(host, Hand::Main)?;
    if stack.item() != keys.gun {
        return None;
    }
    GunItemState::read_from_stack(&stack)
}

fn inventory(host: &dyn ClientHost) -> Vec<ItemStack> {
    host.local_player().and_then(|p| p.inventory(host)).unwrap_or_default()
}

/// A translation from the game's language files, else the gunpack's, else the key.
fn tr(host: &dyn ClientHost, key: &str) -> String {
    host.translate(key).or_else(|| crate::gunpack::lang::translate(key)).unwrap_or_else(|| key.to_owned())
}

/// The recipe's workbench tab, as TaCZ's `GunSmithTableResult.getGroup`.
fn group_of(store: &GunPackStore, recipe: &GunSmithTableRecipe) -> String {
    let result = &recipe.result;
    let group = result.group.clone().or_else(|| {
        let id = result.id.as_ref()?;
        match result.result_type.as_str() {
            "gun" => store.guns_index.get(id).map(|i| i.gun_type.to_ascii_lowercase()),
            "attachment" => store
                .attachments_index
                .get(id)
                .and_then(|i| serde_json::to_value(i.attachment_type).ok()?.as_str().map(str::to_owned)),
            "ammo" => Some("ammo".into()),
            _ => None,
        }
    });
    match group {
        Some(g) if g.contains(':') => g,
        Some(g) => format!("tacz:{g}"),
        None => "tacz:misc".into(),
    }
}

/// Whether the result goes with what the player holds (the "by hand" filter).
fn goes_with(store: &GunPackStore, recipe: &GunSmithTableRecipe, hand: &ItemStack) -> bool {
    let Some(id) = recipe.result.id.as_ref() else { return false };
    let kind_of = |att: &ResourceId| store.attachments_index.get(att).map(|i| i.attachment_type);
    if let Some(gun) = GunItemState::read_from_stack(hand) {
        return match recipe.result.result_type.as_str() {
            "ammo" => store.get_gun_data(&gun.gun_id).is_some_and(|d| &d.ammo == id),
            "attachment" => kind_of(id).is_some_and(|k| fits(store, &gun.gun_id, id, k)),
            _ => false,
        };
    }
    if let Some(att) = read_attachment_id_from_stack(hand) {
        return recipe.result.result_type == "gun" && kind_of(&att).is_some_and(|k| fits(store, id, &att, k));
    }
    true
}

/// The recipes of the open tab, in the original's order.
fn listed<'a>(host: &dyn ClientHost, store: &'a GunPackStore, smith: &Smith) -> Vec<&'a ResourceId> {
    let Some(tab) = smith.tabs.get(smith.tab) else { return Vec::new() };
    let hand = host
        .local_player()
        .and_then(|p| host.living(p.entity())?.hand_item(host, Hand::Main));
    let mut out: Vec<(i32, &ResourceId)> = store
        .recipes
        .iter()
        .filter(|(_, r)| group_of(store, r) == tab.id)
        .filter(|(_, r)| !smith.by_hand || hand.as_ref().is_none_or(|h| goes_with(store, r, h)))
        .filter_map(|(recipe_id, r)| {
            let id = r.result.id.as_ref()?;
            let sort = match r.result.result_type.as_str() {
                "gun" => store.guns_index.get(id)?.sort,
                "ammo" => store.ammo_index.get(id)?.sort,
                _ => store.attachments_index.get(id)?.sort,
            };
            Some((sort as i32, recipe_id))
        })
        .collect();
    out.sort();
    out.into_iter().map(|(_, id)| id).collect()
}

enum Action {
    Nothing,
    Tab(usize),
    TabPage(i32),
    Page(i32),
    Select(ResourceId),
    Craft(ResourceId),
    Scale(f32),
    Filter,
    Slot(Option<AttachmentType>),
    Install(AttachmentType, i32),
    InstallVirtual(AttachmentType, ResourceId),
    SetVariant(AttachmentType, String),
    SetAdapter(AttachmentType, String),
    CycleFireMode,
    Remove(AttachmentType),
    LaserColor(AttachmentType, u32),
    Stats,
}

enum Look {
    /// A part of an original texture: its place normally and under the pointer, and on the sheet.
    Blit { sheet: &'static str, uv: [f32; 2], hover: [f32; 2], src: [f32; 2], label: &'static str },
    /// The original's flat translucent button.
    Flat(String),
    /// A square of `refit_slot`, with an item picture or one of the slot glyphs.
    Slot { icon: Icon, glyph: Option<f32>, selected: bool },
    /// Laser color preset swatch (`0xRRGGBB`, active).
    Color(u32, bool),
    TypeTab { icon: Icon, selected: bool },
    Result { icon: Icon, name: String, selected: bool },
}

#[derive(Clone)]
enum Icon {
    Sprite(String, f32, f32),
    Item(ItemKey),
    None,
}

struct Widget {
    rect: [f32; 4],
    look: Look,
    action: Action,
    tip: Option<String>,
}

fn widget(rect: [f32; 4], look: Look, action: Action) -> Widget {
    Widget { rect, look, action, tip: None }
}

fn slot_icon_of(cr: &ClientRenderState, store: &GunPackStore, kind: SlotKind, stack: &ItemStack) -> Icon {
    slot_texture_for(kind, stack, store, cr)
        .and_then(|t| resolve_slot_sprite(cr, &t))
        .map(|(sprite, w, h)| Icon::Sprite(sprite, w as f32, h as f32))
        .unwrap_or(Icon::None)
}

/// The picture and name of a gun, ammo or attachment.
fn content(
    host: &dyn ClientHost,
    store: &GunPackStore,
    keys: Keys,
    cr: &ClientRenderState,
    kind: &str,
    id: &ResourceId,
) -> (Icon, String) {
    use crate::gunpack::lang::{ammo_name, attachment_name, gun_name};
    let (slot, key, name) = match kind {
        "gun" | "GunId" => (SlotKind::Gun, keys.gun, gun_name(id.namespace(), id.path())),
        "ammo" | "AmmoId" => (SlotKind::Ammo, keys.ammo, ammo_name(id.namespace(), id.path())),
        _ => (SlotKind::Attachment, keys.attachment, attachment_name(id.namespace(), id.path())),
    };
    let icon = ItemStack::new(key, 1).map(|mut st| {
        match slot {
            SlotKind::Gun => write_gun_request(Some(host), &mut st, id),
            SlotKind::Ammo => write_ammo_id_to_stack(Some(host), &mut st, id),
            SlotKind::Attachment => write_attachment_id_to_stack(Some(host), &mut st, id),
        }
        slot_icon_of(cr, store, slot, &st)
    });
    (icon.unwrap_or(Icon::None), name)
}

fn smith_origin(size: [f32; 2]) -> [f32; 2] {
    [((size[0] - 344.0) * 0.5).floor(), ((size[1] - 186.0) * 0.5).floor()]
}

fn smith_widgets(
    host: &dyn ClientHost,
    store: &GunPackStore,
    keys: Keys,
    cr: &ClientRenderState,
    size: [f32; 2],
    smith: &Smith,
) -> Vec<Widget> {
    let [l, t] = smith_origin(size);
    let mut out = Vec::new();
    let blit = |uv: [f32; 2], hover: [f32; 2], w: f32, h: f32| Look::Blit {
        sheet: "table",
        uv,
        hover,
        src: [w, h],
        label: "",
    };
    out.push(widget([l + 136.0, t + 4.0, 18.0, 20.0], blit([0.0, 162.0], [0.0, 182.0], 18.0, 20.0), Action::TabPage(-1)));
    out.push(widget([l + 327.0, t + 4.0, 18.0, 20.0], blit([20.0, 162.0], [20.0, 182.0], 18.0, 20.0), Action::TabPage(1)));
    for (i, (n, tab)) in smith.tabs.iter().enumerate().skip(smith.tab_page * 7).take(7).enumerate() {
        let icon = match ResourceId::parse(&tab.icon.1) {
            Ok(id) if !tab.icon.0.is_empty() => content(host, store, keys, cr, &tab.icon.0, &id).0,
            _ => mod_api::Identifier::parse(&tab.icon.1)
                .ok()
                .and_then(|id| host.item_key(&id))
                .map_or(Icon::None, Icon::Item),
        };
        let mut w = widget(
            [l + 157.0 + 24.0 * i as f32, t + 2.0, 24.0, 25.0],
            Look::TypeTab { icon, selected: n == smith.tab },
            Action::Tab(n),
        );
        w.tip = Some(tr(host, &tab.name_key));
        out.push(w);
    }
    let list = listed(host, store, smith);
    if !list.is_empty() {
        out.push(widget([l + 143.0, t + 56.0, 96.0, 6.0], blit([40.0, 166.0], [40.0, 172.0], 96.0, 6.0), Action::Page(-1)));
        out.push(widget([l + 143.0, t + 171.0, 96.0, 6.0], blit([40.0, 186.0], [40.0, 192.0], 96.0, 6.0), Action::Page(1)));
    }
    for (i, recipe_id) in list.iter().skip(smith.page * 6).take(6).enumerate() {
        let Some(result) = store.recipes.get(*recipe_id).map(|r| &r.result) else { continue };
        let Some(id) = result.id.as_ref() else { continue };
        let (icon, name) = content(host, store, keys, cr, &result.result_type, id);
        let selected = smith.selected.as_ref() == Some(*recipe_id);
        out.push(widget(
            [l + 144.0, t + 66.0 + 17.0 * i as f32, 94.0, 16.0],
            Look::Result { icon, name, selected },
            Action::Select((*recipe_id).clone()),
        ));
    }
    let mut filter = widget(
        [l - 10.0, t, 9.0, 9.0],
        Look::Flat("F".into()),
        Action::Filter,
    );
    filter.tip = Some(tr(host, if smith.by_hand { "gui.tacz.gun_smith_table.filter.on" } else { "gui.tacz.gun_smith_table.filter" }));
    out.push(filter);
    for (x, u, step) in [(5.0, 188.0, 20.0), (17.0, 200.0, -20.0), (29.0, 212.0, 0.0)] {
        out.push(widget([l + x, t + 5.0, 10.0, 10.0], blit([u, 173.0], [u, 183.0], 10.0, 10.0), Action::Scale(step)));
    }
    let craft = smith.selected.clone().filter(|id| list.contains(&id));
    out.push(widget(
        [l + 289.0, t + 162.0, 48.0, 18.0],
        Look::Blit {
            sheet: "table",
            uv: [138.0, 164.0],
            hover: [138.0, if craft.is_some() { 182.0 } else { 164.0 }],
            src: [48.0, 18.0],
            label: "gui.tacz.gun_smith_table.craft",
        },
        craft.map_or(Action::Nothing, Action::Craft),
    ));
    out
}

fn refit_widgets(
    host: &dyn ClientHost,
    store: &GunPackStore,
    keys: Keys,
    cr: &ClientRenderState,
    size: [f32; 2],
    state: &State,
) -> Vec<Widget> {
    let mut out = Vec::new();
    let Some(item) = held(host, keys) else { return out };
    let allowed = store.get_gun_data(&item.gun_id).map(|d| d.allow_attachment_types.clone()).unwrap_or_default();
    let mut x = size[0] - 30.0;
    for (i, kind) in ATTACHMENT_TYPES.iter().copied().enumerate() {
        let allow = allowed.contains(&kind);
        let selected = state.slot == Some(kind);
        let installed = item.attachments.get(&kind);
        let (icon, name) = match installed {
            Some(a) => content(host, store, keys, cr, "attachment", &a.attachment_id),
            None => (Icon::None, String::new()),
        };
        // Grip, laser, muzzle, scope, stock, magazine, then the crossed-out slot.
        let glyph = [3.0, 2.0, 4.0, 0.0, 1.0, 5.0][i];
        let glyph = installed.is_none().then_some(32.0 * if allow { glyph } else { 6.0 });
        let target = if !allow || selected { None } else { Some(kind) };
        let mut w = widget([x, 10.0, SLOT, SLOT], Look::Slot { icon, glyph, selected }, Action::Slot(target));
        let slot_name = serde_json::to_value(kind).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
        let label = tr(host, &format!("tooltip.tacz.attachment.{slot_name}"));
        w.tip = Some(if name.is_empty() { label } else { format!("{label}: {name}") });
        out.push(w);
        if selected && installed.is_some() {
            let mut unload = widget(
                [x + 5.0, 10.0 + SLOT + 2.0, 8.0, 8.0],
                Look::Blit { sheet: "unload", uv: [80.0, 0.0], hover: [0.0, 0.0], src: [80.0, 80.0], label: "" },
                Action::Remove(kind),
            );
            unload.tip = Some(tr(host, "tooltip.tacz.refit.unload"));
            out.push(unload);
            if kind == AttachmentType::Scope {
                let current_adapter = installed
                    .and_then(|a| a.adapter_id.as_deref())
                    .unwrap_or("");
                let row_y = 10.0 + SLOT + 14.0;
                for (ai, (adapter_id, label, _)) in
                    super::mounted::SCOPE_SLOT_ADAPTERS.iter().enumerate()
                {
                    let active = current_adapter == *adapter_id;
                    let text = if active {
                        format!("> {label}")
                    } else {
                        (*label).to_owned()
                    };
                    let mut btn = widget(
                        [(x - 54.0).max(8.0), row_y + (ai as f32) * 11.0, 68.0, 10.0],
                        Look::Flat(text),
                        Action::SetAdapter(kind, (*adapter_id).to_owned()),
                    );
                    btn.tip = Some(format!("Adapter: {label}"));
                    out.push(btn);
                }
            }
            if let Some(inst) = installed {
                let next_var = if inst.display_id.is_some() {
                    String::new()
                } else {
                    store
                        .attachments_index
                        .get(&inst.attachment_id)
                        .map(|idx| idx.display.to_string())
                        .unwrap_or_default()
                };
                if !next_var.is_empty() || inst.display_id.is_some() {
                    let vlabel = if inst.display_id.is_some() { "Reset" } else { "Var" };
                    let mut vbtn = widget(
                        [x + 15.0, 10.0 + SLOT + 2.0, 22.0, 8.0],
                        Look::Flat(vlabel.to_owned()),
                        Action::SetVariant(kind, next_var),
                    );
                    vbtn.tip = Some("Toggle attachment variant".to_owned());
                    out.push(vbtn);
                }
            }
            if kind == AttachmentType::Laser {
                const LASER_SWATCHES: [u32; 8] = [
                    0xFF2222, 0xFF8800, 0xFFEE22, 0x22FF44, 0x00FFFF, 0x2288FF, 0xFF22FF, 0xFFFFFF,
                ];
                let current_rgb = installed.and_then(|a| a.laser_color).map(|c| c & 0xFF_FFFF);
                let row_y = 10.0 + SLOT + 14.0;
                for (ci, rgb) in LASER_SWATCHES.iter().copied().enumerate() {
                    let sx = (x - 42.0 + (ci as f32) * 11.0).max(8.0);
                    let mut sw = widget(
                        [sx, row_y, 9.0, 9.0],
                        Look::Color(rgb, current_rgb == Some(rgb)),
                        Action::LaserColor(kind, rgb),
                    );
                    sw.tip = Some(format!("#{rgb:06X}"));
                    out.push(sw);
                }
            }
        }
        x -= SLOT;
    }
    if let Some(kind) = state.slot {
        enum RefitEntry {
            Virtual(ResourceId),
            Inventory(i32, ResourceId),
        }
        let mut entries: Vec<RefitEntry> = Vec::new();
        if let Some(entry) = store
            .get_gun_data(&item.gun_id)
            .and_then(|gd| gd.builtin_attachments.get(&kind))
        {
            for id in entry.all_ids() {
                entries.push(RefitEntry::Virtual(id.clone()));
            }
        }
        for (nth, s) in inventory(host).into_iter().enumerate() {
            if s.item() == keys.attachment
                && let Some(id) = read_attachment_id_from_stack(&s)
                && fits(store, &item.gun_id, &id, kind)
            {
                entries.push(RefitEntry::Inventory(nth as i32, id));
            }
        }
        let pages = entries.len().div_ceil(PER_PAGE).max(1);
        let page = state.page.min(pages - 1);
        let x = size[0] - 30.0;
        for (i, entry) in entries.into_iter().skip(page * PER_PAGE).take(PER_PAGE).enumerate() {
            match entry {
                RefitEntry::Virtual(id) => {
                    let (icon, name) = content(host, store, keys, cr, "attachment", &id);
                    let mut w = widget(
                        [x, 50.0 + SLOT * i as f32, SLOT, SLOT],
                        Look::Slot { icon, glyph: None, selected: false },
                        Action::InstallVirtual(kind, id),
                    );
                    w.tip = Some(format!("{name} (Built-in)"));
                    out.push(w);
                }
                RefitEntry::Inventory(nth, id) => {
                    let (icon, name) = content(host, store, keys, cr, "attachment", &id);
                    let mut w = widget(
                        [x, 50.0 + SLOT * i as f32, SLOT, SLOT],
                        Look::Slot { icon, glyph: None, selected: false },
                        Action::Install(kind, nth),
                    );
                    w.tip = Some(name);
                    out.push(w);
                }
            }
        }
        let turn = |y: f32, v: f32, by: i32| {
            widget(
                [x, y, 18.0, 8.0],
                Look::Blit { sheet: "page", uv: [0.0, v], hover: [0.0, v], src: [180.0, 80.0], label: "" },
                Action::Page(by),
            )
        };
        if page > 0 {
            out.push(turn(40.0, 0.0, -1));
        }
        if page + 1 < pages {
            out.push(turn(50.0 + SLOT * PER_PAGE as f32 + 2.0, 80.0, 1));
        }
    }
    let toggle = if state.show_stats {
        let mut fm = widget(
            [11.0, 11.0, 288.0, 12.0],
            Look::Flat(String::new()),
            Action::CycleFireMode,
        );
        fm.tip = Some("Click to switch fire mode".to_owned());
        out.push(fm);
        widget(
            [11.0, 26.0 + 10.0 * stat_rows() as f32, 288.0, 12.0],
            Look::Flat(tr(host, "gui.tacz.gun_refit.property_diagrams.hide")),
            Action::Stats,
        )
    } else {
        widget([11.0, 11.0, 288.0, 16.0], Look::Flat(tr(host, "gui.tacz.gun_refit.property_diagrams.show")), Action::Stats)
    };
    out.push(toggle);
    out
}

fn inside(rect: [f32; 4], at: [f32; 2]) -> bool {
    at[0] >= rect[0] && at[0] < rect[0] + rect[2] && at[1] >= rect[1] && at[1] < rect[1] + rect[3]
}

fn centred(draw: &mut dyn DrawContext, text: &str, at: [f32; 2], argb: u32) {
    let w = draw.text_width(text);
    draw.text(text, [(at[0] - w * 0.5).floor(), at[1]], argb, false);
}

fn draw_icon(draw: &mut dyn DrawContext, icon: &Icon, at: [f32; 2]) {
    match icon {
        Icon::Sprite(sprite, w, h) => {
            draw.sprite(sprite, [0.0, 0.0, *w, *h], [at[0], at[1], 16.0, 16.0], None);
        }
        Icon::Item(item) => {
            draw.item(*item, at, 16.0);
        }
        Icon::None => {}
    }
}

fn blit(
    draw: &mut dyn DrawContext,
    cr: &ClientRenderState,
    sheet: &str,
    src: [f32; 4],
    dst: [f32; 4],
) -> bool {
    draw.sprite(&ui_sprite(cr, sheet), src, dst, None)
}

/// One button; flat colours stand in when the original picture is not there.
fn draw_widget(
    host: &dyn ClientHost,
    draw: &mut dyn DrawContext,
    cr: &ClientRenderState,
    w: &Widget,
    hover: bool,
    now_ms: i64,
) {
    let [x, y, width, height] = w.rect;
    let flat = |draw: &mut dyn DrawContext, lit: bool| draw.fill(w.rect, if lit { 0xFF00_CDCD } else { 0xFF3F_3F3F });
    match &w.look {
        Look::Blit { sheet, uv, hover: over, src, label } => {
            let [u, v] = if hover { *over } else { *uv };
            // The page arrows of the refit list are drawn one pixel in until pointed at.
            let (from, to) = if *sheet == "page" && !hover {
                ([u + 10.0, v + 10.0, 160.0, 60.0], [x + 1.0, y + 1.0, width - 2.0, height - 2.0])
            } else {
                ([u, v, src[0], src[1]], w.rect)
            };
            if !blit(draw, cr, sheet, from, to) {
                flat(draw, hover);
            }
            if !label.is_empty() {
                let colour = if matches!(w.action, Action::Nothing) { 0xFF88_8888 } else { 0xFFFF_FFFF };
                centred(draw, &tr(host, label), [x + 23.0, y + 5.0], colour);
            }
        }
        Look::Flat(label) => {
            draw.fill(w.rect, 0xAF22_2222);
            if hover {
                for edge in [[x, y, width, 1.0], [x, y + height - 1.0, width, 1.0], [x, y, 1.0, height], [x + width - 1.0, y, 1.0, height]] {
                    draw.fill(edge, 0xFFF3_EFE0);
                }
            }
            let tw = draw.text_width(label);
            draw.text(label, [(x + (width - tw) * 0.5).floor(), y + ((height - 8.0) * 0.5).floor()], 0xFFF3_EFE0, true);
        }
        Look::Color(rgb, selected) => {
            let border = if hover || *selected { 0xFFFF_FFFF } else { 0xFF20_2020 };
            draw.fill(w.rect, border);
            draw.fill([x + 1.0, y + 1.0, width - 2.0, height - 2.0], 0xFF00_0000 | *rgb);
        }
        Look::Slot { icon, glyph, selected } => {
            let lit = hover || *selected;
            let drawn = if lit {
                blit(draw, cr, "slot", [0.0, 0.0, 18.0, 18.0], w.rect)
            } else {
                blit(draw, cr, "slot", [1.0, 1.0, 16.0, 16.0], [x + 1.0, y + 1.0, 16.0, 16.0])
            };
            if !drawn {
                flat(draw, lit);
            }
            match glyph {
                Some(u) => {
                    blit(draw, cr, "icons", [*u, 0.0, 32.0, 32.0], [x + 2.0, y + 2.0, 14.0, 14.0]);
                }
                None => draw_icon(draw, icon, [x + 1.0, y + 1.0]),
            }
        }
        Look::TypeTab { icon, selected } => {
            let v = if hover { 229.0 } else { 204.0 };
            let u = if *selected { 0.0 } else { 26.0 };
            if !blit(draw, cr, "table", [u, v, 24.0, 25.0], w.rect) {
                flat(draw, *selected);
            }
            draw_icon(draw, icon, [x + 4.0, y + 5.0]);
        }
        Look::Result { icon, name, selected } => {
            let (src, dst) = match (selected, hover) {
                (true, true) => ([52.0, 229.0, 96.0, 18.0], [x - 1.0, y - 1.0, width + 2.0, height + 2.0]),
                (true, false) => ([53.0, 230.0, 94.0, 16.0], w.rect),
                (false, true) => ([52.0, 211.0, 96.0, 18.0], [x - 1.0, y - 1.0, width + 2.0, height + 2.0]),
                (false, false) => ([53.0, 212.0, 94.0, 16.0], w.rect),
            };
            if !blit(draw, cr, "table", src, dst) {
                flat(draw, *selected);
            }
            draw_icon(draw, icon, [x + 1.0, y]);
            // A long name scrolls back and forth, as vanilla's button labels do.
            let spare = draw.text_width(name) - 72.0;
            let slide = if spare > 0.0 {
                let period = (spare * 0.5).max(3.0);
                let t = now_ms as f32 / 1000.0 / period * std::f32::consts::TAU;
                ((std::f32::consts::FRAC_PI_2 * t.cos()).sin() * 0.5 + 0.5) * spare
            } else {
                0.0
            };
            let _ = draw.push_clip([x + 20.0, y, 72.0, height]);
            draw.text(name, [x + 20.0 - slide.floor(), y + 4.0], 0xFFFF_FFFF, true);
            let _ = draw.pop_clip();
        }
    }
}

fn material_count(host: &dyn ClientHost, inventory: &[ItemStack], spec: &IngredientSpec) -> u32 {
    inventory.iter().filter(|s| ingredient_matches(host, s.item(), spec)).map(|s| s.count()).sum()
}

#[allow(clippy::too_many_arguments)]
fn draw_smith(
    host: &dyn ClientHost,
    draw: &mut dyn DrawContext,
    store: &GunPackStore,
    keys: Keys,
    cr: &ClientRenderState,
    size: [f32; 2],
    creative: bool,
    smith: &Smith,
    preview: Option<&Preview>,
    now_ms: i64,
) {
    let [l, t] = smith_origin(size);
    draw.fill_gradient([0.0, 0.0, size[0], size[1]], 0xC010_1010, 0xD010_1010);
    if !blit(draw, cr, "side", [0.0, 0.0, 134.0, 186.0], [l, t, 134.0, 186.0]) {
        draw.fill([l, t, 134.0, 186.0], 0xFFBA_BABA);
    }
    if !blit(draw, cr, "table", [0.0, 0.0, 208.0, 160.0], [l + 136.0, t + 27.0, 208.0, 160.0]) {
        draw.fill([l + 136.0, t + 27.0, 208.0, 160.0], 0xFFBA_BABA);
    }
    let grey = 0xFF55_5555;
    centred(draw, &tr(host, "gui.tacz.gun_smith_table.preview"), [l + 108.0, t + 5.0], grey);
    if let Some(tab) = smith.tabs.get(smith.tab) {
        draw.text(&tr(host, &tab.name_key), [l + 150.0, t + 32.0], grey, false);
    }
    draw.text(&tr(host, "gui.tacz.gun_smith_table.ingredient"), [l + 254.0, t + 50.0], grey, false);

    let Some(recipe) = smith.selected.as_ref().and_then(|id| store.recipes.get(id)) else { return };
    let count = tr(host, "gui.tacz.gun_smith_table.count").replace("%s", &recipe.result.count.to_string());
    draw.text(&count, [l + 254.0, t + 140.0], grey, false);

    let inventory = inventory(host);
    for (i, material) in recipe.materials.iter().take(12).enumerate() {
        // One wide column while the list is short, the original's two beyond that.
        let columns = if recipe.materials.len() > 4 { 2 } else { 1 };
        let x = l + 254.0 + 45.0 * (i % columns) as f32;
        let y = t + 62.0 + 17.0 * (i / columns) as f32;
        // A tag with several items shows them in turn.
        if let Some(item) = representative_item(host, &material.item, (now_ms / 1000) as usize) {
            draw.item(item, [x, y], 16.0);
        }
        let (label, colour) = if creative {
            (format!("{}/\u{221e}", material.count), 0xFFFF_FFFF)
        } else {
            let have = material_count(host, &inventory, &material.item);
            let colour = if have >= material.count { 0xFFFF_FFFF } else { 0xFFFF_0000 };
            (format!("{}/{have}", material.count), colour)
        };
        // Two columns are 45 wide: when both numbers do not fit, the needed one stays.
        let label = if columns == 2 && draw.text_width(&label) > 29.0 { material.count.to_string() } else { label };
        draw.text(&label, [x + 17.0, y + 5.0], colour, true);
    }

    // Rounds without a model show their picture instead.
    if preview.is_some_and(|p| p.quads.is_empty())
        && let Some(id) = recipe.result.id.as_ref()
        && let Icon::Sprite(sprite, w, h) = content(host, store, keys, cr, &recipe.result.result_type, id).0
    {
        draw.sprite(&sprite, [0.0, 0.0, w, h], [l + 35.0, t + 34.0, 64.0, 64.0], None);
    }
    if let Some(preview) = preview.filter(|p| !p.quads.is_empty()) {
        let quads: Vec<SceneTexturedQuad> = preview
            .quads
            .iter()
            .map(|(corners, uv)| SceneTexturedQuad::new(preview.sprite.clone(), *corners, *uv, 0xFFFF_FFFF))
            .collect();
        // One turn every eight seconds, tipped fifteen degrees, as the original's.
        let yaw = (now_ms % 8000) as f32 * 0.045;
        let view = SceneView::new([0.0; 3], yaw, 15.0, 104.0 / preview.extent * smith.scale / 70.0);
        if let Err(e) = draw.draw_scene_with_quads(
            [l + 3.0, t + 16.0, l + 131.0, t + 115.0],
            &Scene::new(Vec::new()),
            view,
            &quads,
        ) {
            log::warn!("[tacz] preview of {} faces refused: {e:?}", quads.len());
        }
    }

    // The mod API cannot scale text, so the pack's card keeps to the lines that fit at full size.
    let pack = &smith.pack;
    if !pack.name.is_empty() {
        let line = |draw: &mut dyn DrawContext, n: f32, text: &str| {
            let _ = draw.push_clip([l + 5.0, t + 121.0, 124.0, 63.0]);
            draw.text(text, [l + 6.0, t + 122.0 + 10.0 * n], 0xFF44_4444, false);
            let _ = draw.pop_clip();
        };
        line(draw, 0.0, &tr(host, &pack.name));
        line(draw, 1.0, &format!("v{}", pack.version));
        for (n, (key, value)) in [("license", &pack.license), ("authors", &pack.authors), ("date", &pack.date)].into_iter().enumerate() {
            let label = tr(host, &format!("gui.tacz.gun_smith_table.{key}"));
            line(draw, 2.0 + n as f32, &format!("{label}{value}"));
        }
    }
}

/// Rows of the property diagram under the fire mode.
fn stat_rows() -> usize {
    18
}

/// TaCZ's `GunPropertyDiagrams`: each value as a bar, green or red where attachments change it.
fn draw_stats(host: &dyn ClientHost, draw: &mut dyn DrawContext, store: &GunPackStore, item: &GunItemState) {
    let Some(gun) = store.get_gun_data(&item.gun_id) else { return };
    let mut bare = item.clone();
    bare.attachments.clear();
    let (Ok(now), Ok(base)) = (
        AttachmentCacheProperty::recompute(gun, item, store, None),
        AttachmentCacheProperty::recompute(gun, &bare, store, None),
    ) else {
        return;
    };
    let (x, y) = (11.0, 11.0);
    draw.fill([x, y, 288.0, 14.0 + 10.0 * stat_rows() as f32], 0xAF22_2222);
    let grey = 0xFFCC_CCCC;
    let mode = match item.fire_mode {
        FireMode::Auto => "auto",
        FireMode::Semi => "semi",
        FireMode::Burst => "burst",
        _ => "unknown",
    };
    let mode = format!(
        "{}{}",
        tr(host, "gui.tacz.gun_refit.property_diagrams.fire_mode"),
        tr(host, &format!("gui.tacz.gun_refit.property_diagrams.{mode}"))
    );
    draw.text(&mode, [x + 17.0, y + 5.0], grey, false);

    let capacity = |i: &GunItemState| crate::gun_fsm::reload_bolt::effective_max_ammo(gun, i, Some(store)) as f32;
    let spread = |c: &AttachmentCacheProperty, key: &str| c.inaccuracy.get(key).copied().unwrap_or(0.0);
    let aim_accuracy = |c: &AttachmentCacheProperty| (1.0 - (spread(c, "aim") * 0.5).clamp(0.0, 1.0)) * 100.0;
    let label_or = |key: &str, fallback: &str| {
        let full_key = format!("gui.tacz.gun_refit.property_diagrams.{key}");
        let t = tr(host, &full_key);
        if t == full_key { fallback.to_owned() } else { t }
    };
    let fmt_int = |v: f32| format!("{v:.0}");
    let fmt_s = |v: f32| format!("{v:.2}s");
    let fmt_ms = |v: f32| format!("{v:.0}m/s");
    let fmt_pct = |v: f32| format!("{:.1}%", v * 100.0);
    let fmt_f2 = |v: f32| format!("{v:.2}");
    let fmt_m = |v: f32| format!("{v:.1}m");
    let fmt_x = |v: f32| format!("x{v:.2}");
    let fmt_pct100 = |v: f32| format!("{v:.1}%");
    let fmt_rpm = |v: f32| format!("{v:.0}rpm");
    let fmt_kg = |v: f32| format!("{v:.2}kg");
    // (label, value, value without attachments, full bar, more_is_better, format, suffix_delta_scale)
    let rows: [(String, f32, f32, f32, bool, &dyn Fn(f32) -> String, bool); 18] = [
        (label_or("ammo_capacity", "Ammo"), capacity(item), capacity(&bare), 100.0, true, &fmt_int, false),
        (label_or("sprint_time", "SPT"), gun.sprint_time, gun.sprint_time, 0.5, false, &fmt_s, false),
        (label_or("ads_time", "ADS"), now.ads_time, base.ads_time, 0.5, false, &fmt_s, false),
        (label_or("ammo_speed", "Ammo Speed"), now.ammo_speed, base.ammo_speed, 600.0, true, &fmt_ms, false),
        (label_or("armor_ignore", "AP Ratio"), now.armor_ignore, base.armor_ignore, 1.0, true, &fmt_pct, true),
        (label_or("damage", "Damage"), now.damage, base.damage, 50.0, true, &fmt_f2, false),
        (label_or("effective_range", "Eff.Range"), now.effective_range, base.effective_range, 100.0, true, &fmt_m, false),
        (label_or("head_shot", "Headshot"), now.head_shot_multiplier, base.head_shot_multiplier, 5.0, true, &fmt_x, false),
        (label_or("inaccuracy", "Hipfire"), spread(&now, "stand"), spread(&base, "stand"), 10.0, false, &fmt_f2, false),
        (label_or("sneak_inaccuracy", "Sneak Spread"), spread(&now, "sneak"), spread(&base, "sneak"), 10.0, false, &fmt_f2, false),
        (label_or("lie_inaccuracy", "Crawl Spread"), spread(&now, "lie"), spread(&base, "lie"), 10.0, false, &fmt_f2, false),
        (label_or("aim_inaccuracy", "Accuracy"), aim_accuracy(&now), aim_accuracy(&base), 100.0, true, &fmt_pct100, false),
        (label_or("knockback", "Knockback"), now.knockback, base.knockback, 1.0, true, &fmt_f2, false),
        (label_or("pierce", "Pierce"), now.pierce as f32, base.pierce as f32, 5.0, true, &fmt_int, false),
        (label_or("recoil", "Ver.Recoil"), now.recoil_pitch_multiplier, base.recoil_pitch_multiplier, 2.0, false, &fmt_f2, false),
        (label_or("yaw_recoil", "Hor.Recoil"), now.recoil_yaw_multiplier, base.recoil_yaw_multiplier, 2.0, false, &fmt_f2, false),
        (label_or("rpm", "RPM"), now.rpm as f32, base.rpm as f32, 1200.0, true, &fmt_rpm, false),
        (label_or("weight", "Weight"), now.weight, base.weight, 20.0, false, &fmt_kg, false),
    ];
    for (n, (label, value, without, full, more_is_better, show, pct_delta)) in rows.into_iter().enumerate() {
        let ry = y + 15.0 + 10.0 * n as f32;
        draw.text(&label, [x + 5.0, ry], grey, false);
        let (bar, max) = (x + 83.0, 120.0);
        draw.fill([bar, ry + 2.0, max, 4.0], 0xFF00_0000);
        let len = |v: f32| (v / full).clamp(0.0, 1.0) * max;
        let (from, to) = (len(without), len(value));
        draw.fill([bar, ry + 2.0, from.min(to), 4.0], 0xFFFF_FFFF);
        let change = value - without;
        if change.abs() > 1e-4 {
            let colour = if (change > 0.0) == more_is_better { 0xFF55_FF55 } else { 0xFFFF_5555 };
            draw.fill([bar + from.min(to), ry + 2.0, (to - from).abs(), 4.0], colour);
            let delta = if pct_delta {
                format!("{:+.1}%", change * 100.0)
            } else {
                format!("{change:+.2}")
            };
            draw.text(&format!("{} ({delta})", show(value)), [x + 210.0, ry], colour, false);
        } else {
            draw.text(&show(value), [x + 210.0, ry], grey, false);
        }
    }
}

fn is_ours(host: &dyn ClientHost) -> bool {
    host.mod_screen() == Some(crate::MOD_ID)
}

fn widgets(
    host: &dyn ClientHost,
    store: &GunPackStore,
    keys: Keys,
    cr: &ClientRenderState,
    state: &State,
) -> Vec<Widget> {
    match &state.smith {
        Some(smith) => smith_widgets(host, store, keys, cr, state.size, smith),
        None => refit_widgets(host, store, keys, cr, state.size, state),
    }
}

pub fn draw(
    host: &dyn ClientHost,
    draw: &mut dyn DrawContext,
    mouse: [f32; 2],
    store: &GunPackStore,
    keys: Keys,
    creative: bool,
    cr: &ClientRenderState,
) {
    if !is_ours(host) {
        return;
    }
    let size = draw.size();
    let now = crate::client_render::now_millis();
    let Ok(mut state) = STATE.lock() else { return };
    state.size = size;
    if let Some(smith) = &state.smith {
        let preview = gui_preview::current();
        draw_smith(host, draw, store, keys, cr, size, creative, smith, preview.as_ref(), now);
    } else if state.show_stats
        && let Some(item) = held(host, keys)
    {
        draw_stats(host, draw, store, &item);
    }
    let all = widgets(host, store, keys, cr, &state);
    for w in &all {
        draw_widget(host, draw, cr, w, inside(w.rect, mouse), now);
    }
    if let Some(tip) = all.iter().find(|w| inside(w.rect, mouse)).and_then(|w| w.tip.as_ref()) {
        let _ = draw.gui_tooltip(&[Text::literal(tip.clone())], mouse);
    }
}

fn send<T: mod_api::PayloadCodec>(host: &dyn ClientHost, id: &str, packet: &T) {
    if let Ok(bytes) = encode_payload(packet, 4096) {
        let _ = host.queue_payload_to_server(&PayloadId(id.into()), PayloadBytes(bytes));
    }
}

fn step(at: &mut usize, by: i32, count: usize) {
    *at = at.saturating_add_signed(by as isize).min(count.saturating_sub(1));
}

/// Handles a left click on our screen; `true` when the screen is ours.
pub fn click(
    host: &dyn ClientHost,
    mouse: [f32; 2],
    store: &GunPackStore,
    keys: Keys,
    cr: &ClientRenderState,
) -> bool {
    if !is_ours(host) {
        return false;
    }
    let Ok(mut state) = STATE.lock() else { return true };
    let all = widgets(host, store, keys, cr, &state);
    let Some(hit) = all.into_iter().find(|w| inside(w.rect, mouse)) else { return true };
    match hit.action {
        Action::Nothing => {}
        Action::Tab(n) => {
            if let Some(smith) = &mut state.smith {
                smith.tab = n;
                smith.page = 0;
                smith.selected = None;
            }
        }
        Action::TabPage(by) => {
            if let Some(smith) = &mut state.smith {
                step(&mut smith.tab_page, by, smith.tabs.len().div_ceil(7));
            }
        }
        Action::Page(by) => match &mut state.smith {
            Some(smith) => {
                let pages = listed(host, store, smith).len().div_ceil(6);
                step(&mut smith.page, by, pages);
            }
            None => state.page = state.page.saturating_add_signed(by as isize),
        },
        Action::Select(id) => {
            if let Some(smith) = &mut state.smith {
                smith.selected = Some(id);
            }
        }
        Action::Craft(id) => send(host, ID_C2S_CRAFT, &ClientMessageCraft { recipe_id: id.to_string(), menu_id: 0 }),
        Action::Scale(by) => {
            if let Some(smith) = &mut state.smith {
                smith.scale = if by == 0.0 { 70.0 } else { (smith.scale + by).clamp(10.0, 200.0) };
            }
        }
        Action::Filter => {
            if let Some(smith) = &mut state.smith {
                smith.by_hand = !smith.by_hand;
                smith.page = 0;
            }
        }
        Action::Slot(slot) => {
            let now = crate::client_render::now_millis();
            if (now - state.changed_ms) as f32 >= TRANSFORM_MS {
                state.old_slot = state.slot;
                state.slot = slot;
                state.changed_ms = now;
                state.page = 0;
            }
        }
        Action::Install(kind, nth) => send(
            host,
            ID_C2S_REFIT_GUN,
            &ClientMessageRefitGun { gun_slot: 0, attachment_slot: nth, attachment_type: kind as u8 },
        ),
        Action::InstallVirtual(kind, id) => send(
            host,
            ID_C2S_INSTALL_VIRTUAL_ATTACHMENT,
            &ClientMessageInstallVirtualAttachment {
                gun_slot: 0,
                attachment_type: kind as u8,
                attachment_id: id.to_string(),
            },
        ),
        Action::SetVariant(kind, variant_id) => send(
            host,
            ID_C2S_SET_ATTACHMENT_VARIANT,
            &ClientMessageSetAttachmentVariant {
                gun_slot: 0,
                attachment_type: kind as u8,
                variant_id,
            },
        ),
        Action::SetAdapter(kind, adapter_id) => send(
            host,
            ID_C2S_SET_SLOT_ADAPTER,
            &ClientMessageSetSlotAdapter {
                gun_slot: 0,
                attachment_type: kind as u8,
                adapter_id,
            },
        ),
        Action::CycleFireMode => send(host, ID_C2S_FIRE_SELECT, &ClientMessagePlayerFireSelect {}),
        Action::Remove(kind) => send(
            host,
            ID_C2S_UNLOAD_ATTACHMENT,
            &ClientMessageUnloadAttachment { gun_slot: 0, attachment_type: kind as u8 },
        ),
        Action::LaserColor(kind, rgb) => send(
            host,
            ID_C2S_LASER_COLOR,
            &ClientMessageLaserColor {
                gun_slot: 0,
                colors: vec![LaserColorEntry {
                    attachment_type: kind as u8,
                    rgb: (rgb & 0xFF_FFFF) as i32,
                }],
            },
        ),
        Action::Stats => state.show_stats = !state.show_stats,
    }
    true
}

/// The wheel over a workbench's recipe list turns its pages.
pub fn scroll(host: &dyn ClientHost, delta: f64, mouse: [f32; 2], store: &GunPackStore) -> bool {
    if !is_ours(host) {
        return false;
    }
    let Ok(mut state) = STATE.lock() else { return true };
    let [l, t] = smith_origin(state.size);
    if let Some(smith) = &mut state.smith
        && inside([l + 143.0, t + 56.0, 96.0, 121.0], mouse)
    {
        let pages = listed(host, store, smith).len().div_ceil(6);
        step(&mut smith.page, if delta > 0.0 { -1 } else { 1 }, pages);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::parse_tab_icon;

    #[test]
    fn parses_legacy_nbt_and_1_21_component_tab_icons() {
        let legacy: serde_json::Value = serde_json::from_str(
            r#"{ "item": "tacz:modern_kinetic_gun", "nbt": { "GunId": "tacz:glock_17" } }"#,
        )
        .unwrap();
        assert_eq!(parse_tab_icon(&legacy), ("GunId".into(), "tacz:glock_17".into()));

        let snbt: serde_json::Value = serde_json::from_str(
            r#"{ "id": "tacz:ammo", "count": 1, "components": { "minecraft:custom_data": "{AmmoId:\"tacz:762x39\"}" } }"#,
        )
        .unwrap();
        assert_eq!(parse_tab_icon(&snbt), ("AmmoId".into(), "tacz:762x39".into()));

        let obj: serde_json::Value = serde_json::from_str(
            r#"{ "id": "tacz:attachment", "components": { "minecraft:custom_data": { "AttachmentId": "tacz:scope_acog_ta31" } } }"#,
        )
        .unwrap();
        assert_eq!(
            parse_tab_icon(&obj),
            ("AttachmentId".into(), "tacz:scope_acog_ta31".into())
        );
    }
}
