//! Client display config loaders (`GunDisplay`, `AmmoDisplay`, `AttachmentDisplay`),
//! PNG texture decoding, and external gunpack client asset scanning (`<instance>/tacz/`).

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, Cursor, Read};
use std::path::{Path, PathBuf};

use lewton::inside_ogg::OggStreamReader;
use serde::{Deserialize, Deserializer, Serialize};
use zip::ZipArchive;

use crate::gunpack::ResourceId;
use crate::gunpack::jsonc::from_jsonc_str;
use crate::gunpack::store::GunPackStore;

fn default_iron_zoom() -> f32 {
    1.2
}

fn default_model_fov() -> f32 {
    70.0
}

fn default_one_f32() -> f32 {
    1.0
}

/// Ammo counter style in [`GunDisplay`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AmmoCountStyle {
    #[default]
    Normal,
    Percent,
}

/// Reads a `sounds` map, skipping entries that are empty (`""` means "no sound") or malformed
/// instead of failing the whole display file (which would drop the gun's model).
fn lenient_sounds<'de, D>(deserializer: D) -> Result<HashMap<String, SoundEntry>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw: HashMap<String, serde_json::Value> = HashMap::deserialize(deserializer)?;
    let mut out = HashMap::new();
    for (key, value) in raw {
        if value.as_str().is_some_and(str::is_empty) {
            continue;
        }
        if let Ok(entry) = serde_json::from_value::<SoundEntry>(value) {
            out.insert(key, entry);
        }
    }
    Ok(out)
}

/// Sound entry in `GunDisplay.sounds`: either a bare resource id string or a detailed object.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SoundEntry {
    pub id: ResourceId,
    pub volume: f32,
    pub pitch: f32,
    pub volume_random_range: f32,
    pub pitch_random_range: f32,
}

impl<'de> Deserialize<'de> for SoundEntry {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Str(String),
            Obj {
                id: String,
                #[serde(default = "default_one_f32")]
                volume: f32,
                #[serde(default = "default_one_f32")]
                pitch: f32,
                #[serde(default)]
                volume_random_range: f32,
                #[serde(default)]
                pitch_random_range: f32,
            },
        }
        match Raw::deserialize(deserializer)? {
            Raw::Str(s) => {
                let id = ResourceId::parse_with_default(&s, "tacz")
                    .map_err(serde::de::Error::custom)?;
                Ok(Self {
                    id,
                    volume: 1.0,
                    pitch: 1.0,
                    volume_random_range: 0.0,
                    pitch_random_range: 0.0,
                })
            }
            Raw::Obj {
                id,
                volume,
                pitch,
                volume_random_range,
                pitch_random_range,
            } => {
                let id = ResourceId::parse_with_default(&id, "tacz")
                    .map_err(serde::de::Error::custom)?;
                Ok(Self {
                    id,
                    volume,
                    pitch,
                    volume_random_range,
                    pitch_random_range,
                })
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SmokeDirectionEntry {
    #[serde(default)]
    pub plane_angle: f32,
    #[serde(default)]
    pub out_angle: f32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MuzzleFlashDisplay {
    #[serde(default, rename = "type")]
    pub flash_type: Option<String>,
    #[serde(default)]
    pub texture: Option<ResourceId>,
    #[serde(default = "default_one_f32")]
    pub scale: f32,
    #[serde(default)]
    pub smoke_scale: Option<f32>,
    #[serde(default)]
    pub smoke_particle_count: Option<f32>,
    #[serde(default)]
    pub initial_speed_scale: Option<f32>,
    #[serde(default)]
    pub smoke_directions: Vec<SmokeDirectionEntry>,
    #[serde(default)]
    pub smoke_spread_angle: Option<f32>,
    #[serde(default)]
    pub smoke_direction: Option<[f32; 3]>,
    #[serde(default)]
    pub smoke_spread: Option<f32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ShellDisplay {
    #[serde(default)]
    pub model: Option<ResourceId>,
    #[serde(default)]
    pub texture: Option<ResourceId>,
    #[serde(default)]
    pub initial_velocity: [f32; 3],
    #[serde(default)]
    pub random_velocity: [f32; 3],
    #[serde(default)]
    pub acceleration: [f32; 3],
    #[serde(default)]
    pub angular_velocity: [f32; 3],
    #[serde(default = "default_one_f32")]
    pub living_time: f32,
}

fn default_tp_scale() -> [f32; 3] {
    [0.6, 0.6, 0.6]
}

fn default_fixed_scale() -> [f32; 3] {
    [1.2, 1.2, 1.2]
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TransformScaleData {
    #[serde(default = "default_tp_scale")]
    pub thirdperson: [f32; 3],
    #[serde(default = "default_tp_scale")]
    pub ground: [f32; 3],
    #[serde(default = "default_fixed_scale")]
    pub fixed: [f32; 3],
}

impl Default for TransformScaleData {
    fn default() -> Self {
        Self {
            thirdperson: default_tp_scale(),
            ground: default_tp_scale(),
            fixed: default_fixed_scale(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GunTransformDisplay {
    #[serde(default)]
    pub scale: TransformScaleData,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GunAmmoDisplay {
    #[serde(default)]
    pub tracer_color: Option<String>,
    #[serde(default)]
    pub enable_bullet_hole: Option<bool>,
}

/// Entry from `assets/<ns>/display/guns/<id>.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GunDisplay {
    #[serde(default)]
    pub model: Option<ResourceId>,
    #[serde(default)]
    pub texture: Option<ResourceId>,
    #[serde(default)]
    pub hud: Option<ResourceId>,
    #[serde(default)]
    pub hud_empty: Option<ResourceId>,
    #[serde(default)]
    pub slot: Option<ResourceId>,
    #[serde(default)]
    pub ammo_count_style: AmmoCountStyle,
    #[serde(default)]
    pub animation: Option<ResourceId>,
    #[serde(default)]
    pub use_default_animation: Option<String>,
    #[serde(default)]
    pub state_machine: Option<ResourceId>,
    #[serde(default)]
    pub state_machine_param: Option<serde_json::Value>,
    #[serde(default)]
    pub show_crosshair: bool,
    #[serde(default = "default_iron_zoom")]
    pub iron_zoom: f32,
    #[serde(default = "default_model_fov")]
    pub model_fov: f32,
    #[serde(default = "default_model_fov")]
    pub zoom_model_fov: f32,
    #[serde(default)]
    pub muzzle_flash: Option<MuzzleFlashDisplay>,
    #[serde(default)]
    pub shell: Option<ShellDisplay>,
    #[serde(default)]
    pub ammo: Option<GunAmmoDisplay>,
    #[serde(default)]
    pub transform: GunTransformDisplay,
    /// The simpler model and its texture.
    #[serde(default)]
    pub lod: Option<LodDisplay>,
    #[serde(default)]
    pub text_show: HashMap<String, TextShowEntry>,
    #[serde(default, deserialize_with = "lenient_sounds")]
    pub sounds: HashMap<String, SoundEntry>,
}

/// Rangefinder display configuration (`Rangefinder.java:7-42`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RangefinderConfig {
    #[serde(default = "default_rangefinder_max_distance")]
    pub max_distance: f32,
    #[serde(default = "default_rangefinder_refresh_tick")]
    pub refresh_tick: i32,
    #[serde(default)]
    pub show_impact_prediction: bool,
    #[serde(default)]
    pub impact_prediction_color: Option<String>,
    #[serde(default = "default_one_f32")]
    pub impact_prediction_scale: f32,
}

fn default_rangefinder_max_distance() -> f32 {
    512.0
}

fn default_rangefinder_refresh_tick() -> i32 {
    2
}

impl RangefinderConfig {
    pub fn effective_max_distance(&self) -> f32 {
        if self.max_distance < 0.0 { 512.0 } else { self.max_distance }
    }

    pub fn effective_refresh_tick(&self) -> i32 {
        if self.refresh_tick <= 0 { 2 } else { self.refresh_tick }
    }

    pub fn effective_scale(&self) -> f32 {
        if self.impact_prediction_scale <= 0.0 { 1.0 } else { self.impact_prediction_scale }
    }

    pub fn color_argb(&self) -> u32 {
        let Some(raw) = self.impact_prediction_color.as_deref() else {
            return 0xFFFFFFFF;
        };
        let hex = raw.trim().trim_start_matches('#').trim_start_matches("0x").trim_start_matches("0X");
        0xFF00_0000 | (u32::from_str_radix(hex, 16).unwrap_or(0xFFFFFF) & 0xFFFFFF)
    }
}

/// In-world model text overlay (`GunDisplay.text_show`), e.g. digital ammo counter on
/// `ak47`, `rpk`, `type_81`, and `minigun`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextShowEntry {
    #[serde(default = "default_one_f32")]
    pub scale: f32,
    #[serde(default)]
    pub align: Option<String>,
    #[serde(default)]
    pub shadow: bool,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub light: Option<u8>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub rangefinder: Option<RangefinderConfig>,
}

impl TextShowEntry {
    /// Parses `color` (`"#RRGGBB"` or `"0xRRGGBB"`) into packed `0xRRGGBB`, defaulting to white.
    pub fn color_rgb(&self) -> u32 {
        let Some(raw) = self.color.as_deref() else {
            return 0xFFFFFF;
        };
        let hex = raw.trim().trim_start_matches('#').trim_start_matches("0x").trim_start_matches("0X");
        u32::from_str_radix(hex, 16).unwrap_or(0xFFFFFF) & 0xFFFFFF
    }

    /// Formats the overlay string matching TaCZ `PapiManager.getTextShow` placeholders.
    pub fn format_label(&self, ammo_count: u32, rangefinder_text: Option<&str>) -> String {
        let ammo_str = format!("{ammo_count:02}");
        if let Some(rf) = rangefinder_text
            && self.rangefinder.is_some()
        {
            if let Some(tpl) = self.text.as_deref()
                && tpl.contains("%rangefinder%")
            {
                return tpl
                    .replace("%rangefinder%", rf)
                    .replace("%ammo_count%", &ammo_str);
            }
            return rf.to_owned();
        }
        match self.text.as_deref() {
            Some(tpl) if !tpl.is_empty() && !tpl.starts_with("text_show.") => tpl
                .replace("%ammo_count%", &ammo_str)
                .replace("%rangefinder%", rangefinder_text.unwrap_or("---")),
            _ => ammo_str,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LodDisplay {
    pub model: ResourceId,
    pub texture: ResourceId,
}

/// Entry from `assets/<ns>/display/ammo/<id>.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AmmoDisplay {
    #[serde(default)]
    pub model: Option<ResourceId>,
    #[serde(default)]
    pub texture: Option<ResourceId>,
    #[serde(default)]
    pub slot: Option<ResourceId>,
    #[serde(default)]
    pub tracer_color: Option<String>,
    #[serde(default)]
    pub enable_bullet_hole: Option<bool>,
    #[serde(default)]
    pub shell: Option<ShellDisplay>,
    #[serde(default)]
    pub particle: Option<AmmoParticle>,
    #[serde(default)]
    pub hit_surface_particles: Vec<HitSurfaceParticle>,
}

/// Projectile flight trail particle config from `display/ammo/*.json` (`particle` object).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AmmoParticle {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub delta: [f32; 3],
    #[serde(default)]
    pub speed: f32,
    #[serde(default)]
    pub life_time: f32,
    #[serde(default = "default_hit_count")]
    pub count: u32,
}

/// One entry of an ammo display's `hit_surface_particles` (dust where a bullet strikes a block).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HitSurfaceParticle {
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_hit_count")]
    pub count: u32,
    /// Lifetime in ticks.
    #[serde(default = "default_hit_life")]
    pub life_time: f32,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default = "default_one_f32")]
    pub scale: f32,
    #[serde(default)]
    pub surface_offset: f32,
    #[serde(default)]
    pub random_offset: f32,
    /// Blocks per tick along the surface normal.
    #[serde(default)]
    pub normal_speed: f32,
    #[serde(default)]
    pub random_speed: f32,
    /// Cone half-angle in degrees.
    #[serde(default)]
    pub spread_angle: f32,
}

fn default_hit_count() -> u32 {
    1
}

fn default_hit_life() -> f32 {
    8.0
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ScopeLensConfig {
    #[serde(default)]
    pub distortion: f32,
    #[serde(default)]
    pub aberration: f32,
    #[serde(default)]
    pub edge_width: f32,
    #[serde(default)]
    pub vignette_strength: f32,
    #[serde(default)]
    pub vignette_width: f32,
    #[serde(default)]
    pub tint: Option<String>,
    #[serde(default)]
    pub tint_strength: f32,
    #[serde(default)]
    pub vision_mode: Option<String>,
    #[serde(default)]
    pub vision_gain: f32,
    #[serde(default)]
    pub vision_noise: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LaserConfig {
    /// `"#RRGGBB"` or `"0xRRGGBB"` (default `"#FF0000"`, `LaserConfig.java:11`).
    pub default_color: String,
    pub can_edit: bool,
    /// Beam length in blocks (default `25.0`, `LaserConfig.java:17`).
    pub length: f32,
    /// First-person beam width in blocks (default `0.008`, `LaserConfig.java:20`).
    pub width: f32,
    /// Third-person beam length in blocks (default `2.0`, `LaserConfig.java:23`).
    pub third_person_length: f32,
    /// Third-person beam width in blocks (default `0.008`, `LaserConfig.java:26`).
    pub third_person_width: f32,
}

impl Default for LaserConfig {
    fn default() -> Self {
        Self {
            default_color: "#FF0000".to_owned(),
            can_edit: true,
            length: 25.0,
            width: 0.008,
            third_person_length: 2.0,
            third_person_width: 0.008,
        }
    }
}

/// Entry from `assets/<ns>/display/attachments/<id>.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AttachmentDisplay {
    #[serde(default)]
    pub model: Option<ResourceId>,
    #[serde(default)]
    pub texture: Option<ResourceId>,
    #[serde(default)]
    pub slot: Option<ResourceId>,
    #[serde(default)]
    pub scope: bool,
    #[serde(default)]
    pub sight: bool,
    #[serde(default)]
    pub zoom: Vec<f32>,
    /// Which `scope_view` (1-based) each zoom level looks through.
    #[serde(default)]
    pub views: Vec<u8>,
    #[serde(default)]
    pub fov: Option<f32>,
    /// `fov` per entry of `zoom`, for attachments with several.
    #[serde(default)]
    pub views_fov: Vec<f32>,
    /// Texels the gun is held lower by at the hip, to keep a tall scope out of the view.
    #[serde(default)]
    pub idle_scope_height_adjust: f32,
    #[serde(default)]
    pub laser: Option<LaserConfig>,
    #[serde(default)]
    pub scope_lens: Option<ScopeLensConfig>,
    #[serde(default)]
    pub adapter: Option<String>,
    #[serde(default, deserialize_with = "lenient_sounds")]
    pub sounds: HashMap<String, SoundEntry>,
}

/// Decoded RGBA8 PNG texture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedTexture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl DecodedTexture {
    /// Decodes raw PNG bytes into RGBA8 pixels.
    pub fn decode_png(bytes: &[u8]) -> Result<Self, String> {
        let mut decoder = png::Decoder::new(Cursor::new(bytes));
        decoder.set_transformations(
            png::Transformations::EXPAND
                | png::Transformations::ALPHA
                | png::Transformations::STRIP_16,
        );
        let mut reader = decoder.read_info().map_err(|e| format!("png info: {e}"))?;
        let mut buf = vec![0; reader.output_buffer_size()];
        let info = reader
            .next_frame(&mut buf)
            .map_err(|e| format!("png frame: {e}"))?;
        let raw = &buf[..info.buffer_size()];
        let rgba = match info.color_type {
            png::ColorType::Rgba => raw.to_vec(),
            png::ColorType::Rgb => {
                let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
                for chunk in raw.chunks_exact(3) {
                    out.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
                }
                out
            }
            png::ColorType::GrayscaleAlpha => {
                let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
                for chunk in raw.chunks_exact(2) {
                    out.extend_from_slice(&[chunk[0], chunk[0], chunk[0], chunk[1]]);
                }
                out
            }
            png::ColorType::Grayscale => {
                let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
                for &g in raw {
                    out.extend_from_slice(&[g, g, g, 255]);
                }
                out
            }
            other => return Err(format!("unsupported png color type: {other:?}")),
        };
        Ok(Self {
            width: info.width,
            height: info.height,
            rgba,
        })
    }
}

#[derive(Clone, Debug)]
enum AssetSource {
    File(PathBuf),
    ZipEntry {
        archive_path: PathBuf,
        entry_name: String,
    },
}

impl AssetSource {
    fn read_bytes(&self) -> Option<Vec<u8>> {
        match self {
            AssetSource::File(p) => fs::read(p).ok(),
            AssetSource::ZipEntry {
                archive_path,
                entry_name,
            } => {
                let file = File::open(archive_path).ok()?;
                let mut zip = ZipArchive::new(BufReader::new(file)).ok()?;
                let mut entry = zip.by_name(entry_name).ok()?;
                let mut out = Vec::new();
                entry.read_to_end(&mut out).ok()?;
                Some(out)
            }
        }
    }
}

/// Decoded 16-bit interleaved PCM audio from a gunpack `.ogg` file.
#[derive(Clone, Debug)]
pub struct DecodedSound {
    pub samples: Vec<i16>,
    pub sample_rate: u32,
    pub channels: u16,
}

/// Client-side cache of gunpack display configs, Bedrock models, animations, PNGs, and `.ogg` sounds.
#[derive(Default)]
pub struct ClientAssetStore {
    pub gun_displays: HashMap<ResourceId, std::sync::Arc<GunDisplay>>,
    pub ammo_displays: HashMap<ResourceId, AmmoDisplay>,
    pub attachment_displays: HashMap<ResourceId, AttachmentDisplay>,
    /// Raw `assets/<ns>/scripts/*.lua` animation state machine sources.
    pub scripts: std::collections::BTreeMap<ResourceId, String>,
    /// Raw `assets/<ns>/particle_definitions/*.particle.json` texts by file stem.
    pub particle_defs: std::collections::BTreeMap<String, String>,
    geo_sources: HashMap<ResourceId, AssetSource>,
    anim_sources: HashMap<ResourceId, AssetSource>,
    texture_sources: HashMap<ResourceId, AssetSource>,
    sound_sources: HashMap<ResourceId, AssetSource>,
    texture_cache: HashMap<ResourceId, DecodedTexture>,
    sound_cache: HashMap<ResourceId, Vec<u8>>,
    decoded_sound_cache: HashMap<ResourceId, DecodedSound>,
    pub loaded: bool,
    pub loaded_dir: Option<PathBuf>,
    pub loaded_fingerprint: Option<u64>,
    pub generation: u64,
}

fn needs_eager_bytes(rel_slash: &str) -> bool {
    (rel_slash.starts_with("display/") && rel_slash.ends_with(".json"))
        || (rel_slash.starts_with("particle_definitions/")
            && rel_slash.ends_with(".particle.json"))
        || (rel_slash.starts_with("scripts/") && rel_slash.ends_with(".lua"))
}

impl ClientAssetStore {
    pub fn geo_sources_len(&self) -> usize {
        self.geo_sources.len()
    }

    /// Returns `true` when `tacz_dir` has not been loaded yet or its metadata fingerprint changed.
    pub fn needs_reload(&self, tacz_dir: &Path) -> bool {
        if !self.loaded || self.loaded_dir.as_deref() != Some(tacz_dir) {
            return true;
        }
        self.loaded_fingerprint != Some(crate::gunpack::loader::dir_fingerprint(tacz_dir))
    }

    /// Scans `<tacz_dir>` across raw root assets, unpacked directories (`tacz/<pack>/`,
    /// `tacz/custom/<pack>/`), and `.zip` archives (with overlays) in unified override order.
    pub fn load_from_dir(&mut self, tacz_dir: &Path) {
        self.gun_displays.clear();
        self.ammo_displays.clear();
        self.attachment_displays.clear();
        self.scripts.clear();
        self.particle_defs.clear();
        self.geo_sources.clear();
        self.anim_sources.clear();
        self.texture_sources.clear();
        self.sound_sources.clear();
        self.texture_cache.clear();
        self.sound_cache.clear();
        self.decoded_sound_cache.clear();

        let mc_version =
            crate::gunpack::meta::Version::parse(crate::gunpack::loader::DEFAULT_MC_VERSION).ok();
        if let Some(ver) = mc_version {
            for pack in crate::gunpack::loader::discover_packs(tacz_dir, &ver) {
                match pack.kind {
                    crate::gunpack::loader::PackKind::RawRoot(root) => {
                        for sub in crate::gunpack::loader::RAW_ASSET_SUBDIRS {
                            let sub_dir = root.join(sub);
                            if sub_dir.is_dir() {
                                self.walk_asset_dir(&root, "tacz", &sub_dir);
                            }
                        }
                        self.scan_assets_root(&root.join("assets"));
                    }
                    crate::gunpack::loader::PackKind::Dir(dir) => {
                        self.scan_assets_root(&dir.join("assets"));
                        for overlay in &pack.overlays {
                            self.scan_assets_root(&dir.join(overlay).join("assets"));
                        }
                    }
                    crate::gunpack::loader::PackKind::Zip { path, prefix } => {
                        self.scan_zip(&path, &prefix, &pack.overlays);
                    }
                }
            }
        }
        self.loaded = true;
        self.loaded_dir = Some(tacz_dir.to_path_buf());
        self.loaded_fingerprint = Some(crate::gunpack::loader::dir_fingerprint(tacz_dir));
        self.generation = self.generation.wrapping_add(1);
        log::info!(
            "[tacz] ClientAssetStore loaded '{}' (gen={}): displays={}, geo={}, anims={}, textures={}, sounds={}, scripts={}, particles={}",
            tacz_dir.display(),
            self.generation,
            self.gun_displays.len(),
            self.geo_sources.len(),
            self.anim_sources.len(),
            self.texture_sources.len(),
            self.sound_sources.len(),
            self.scripts.len(),
            self.particle_defs.len(),
        );
    }

    /// Loads and decodes all unique `slot` textures referenced by `store` (clamped to `<= 64x64`)
    /// so Horizon's `sprite_source` hook can stitch them directly into the GUI atlas.
    pub fn collect_slot_icons(&mut self, store: &GunPackStore) -> Vec<(ResourceId, DecodedTexture)> {
        let mut wanted = std::collections::BTreeSet::new();
        for id in store.guns_index.keys() {
            if let Some(slot) = self.resolve_gun_display(store, id).and_then(|d| d.slot.clone()) {
                wanted.insert(slot);
            }
        }
        for idx in store.ammo_index.values() {
            if let Some(slot) = self.ammo_displays.get(&idx.display).and_then(|d| d.slot.clone()) {
                wanted.insert(slot);
            }
        }
        for idx in store.attachments_index.values() {
            if let Some(slot) = self
                .attachment_displays
                .get(&idx.display)
                .and_then(|d| d.slot.clone())
            {
                wanted.insert(slot);
            }
        }
        let mut out = Vec::with_capacity(wanted.len());
        for tex_id in wanted {
            let Some(mut tex) = self.get_texture(&tex_id).cloned() else {
                continue;
            };
            while tex.width > 128 || tex.height > 128 {
                tex = super::downscale_rgba_2x(&tex);
            }
            if tex.width > 0
                && tex.height > 0
                && tex.rgba.len() == (tex.width as usize * tex.height as usize * 4)
            {
                out.push((tex_id, tex));
            }
        }
        out
    }

    fn scan_assets_root(&mut self, assets_dir: &Path) {
        let Ok(ns_entries) = fs::read_dir(assets_dir) else {
            return;
        };
        let mut ns_entries: Vec<_> = ns_entries.flatten().collect();
        ns_entries.sort_by_key(|e| e.file_name());
        for ns_entry in ns_entries {
            let ns_path = ns_entry.path();
            if !ns_path.is_dir() {
                continue;
            }
            let Some(ns) = ns_path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            self.walk_asset_dir(&ns_path, ns, &ns_path);
        }
    }

    fn walk_asset_dir(&mut self, root: &Path, ns: &str, current: &Path) {
        let Ok(entries) = fs::read_dir(current) else {
            return;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            if path.is_dir() {
                self.walk_asset_dir(root, ns, &path);
                continue;
            }
            let Ok(rel) = path.strip_prefix(root) else {
                continue;
            };
            let rel_slash = rel.to_string_lossy().replace('\\', "/");
            // Only read display JSONs, particle definitions, and Lua scripts eagerly; models,
            // animations, PNGs, and `.ogg` sounds are lazy-loaded on demand.
            let bytes = if needs_eager_bytes(&rel_slash) {
                fs::read(&path).ok()
            } else {
                None
            };
            self.ingest_asset_entry(
                ns,
                &rel_slash,
                AssetSource::File(path),
                bytes.as_deref(),
            );
        }
    }

    fn scan_zip(&mut self, zip_path: &Path, prefix: &str, overlays: &[String]) {
        let Ok(file) = File::open(zip_path) else {
            return;
        };
        let Ok(mut archive) = ZipArchive::new(BufReader::new(file)) else {
            return;
        };
        let len = archive.len();
        let mut base_entries = Vec::new();
        let mut overlay_entries = Vec::new();
        for i in 0..len {
            let Ok(mut entry) = archive.by_index(i) else {
                continue;
            };
            if entry.is_dir() {
                continue;
            }
            let raw_name = entry.name().to_owned();
            let normalized = crate::gunpack::loader::normalize_zip_entry_name(&raw_name);
            let Some(rel_in_pack) = normalized.strip_prefix(prefix) else {
                continue;
            };
            let (layer, after_assets) = if let Some(rest) = rel_in_pack.strip_prefix("assets/") {
                (None, rest)
            } else if let Some((ov_idx, rest)) = overlays.iter().enumerate().find_map(|(idx, ov)| {
                let p = format!("{ov}/assets/");
                rel_in_pack.strip_prefix(&p).map(|r| (idx, r))
            }) {
                (Some(ov_idx), rest)
            } else {
                continue;
            };
            let Some((ns, rel_slash)) = after_assets.split_once('/') else {
                continue;
            };
            let bytes = if needs_eager_bytes(rel_slash) {
                let mut buf = Vec::new();
                entry.read_to_end(&mut buf).ok().map(|_| buf)
            } else {
                None
            };
            let item = (
                ns.to_owned(),
                rel_slash.to_owned(),
                raw_name,
                bytes,
            );
            match layer {
                None => base_entries.push(item),
                Some(ov_idx) => overlay_entries.push((ov_idx, item)),
            }
        }
        base_entries.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        overlay_entries.sort_by(|a, b| (a.0, &a.1.0, &a.1.1).cmp(&(b.0, &b.1.0, &b.1.1)));
        for (ns, rel_slash, raw_name, bytes) in base_entries {
            self.ingest_asset_entry(
                &ns,
                &rel_slash,
                AssetSource::ZipEntry {
                    archive_path: zip_path.to_path_buf(),
                    entry_name: raw_name,
                },
                bytes.as_deref(),
            );
        }
        for (_, (ns, rel_slash, raw_name, bytes)) in overlay_entries {
            self.ingest_asset_entry(
                &ns,
                &rel_slash,
                AssetSource::ZipEntry {
                    archive_path: zip_path.to_path_buf(),
                    entry_name: raw_name,
                },
                bytes.as_deref(),
            );
        }
    }

    fn ingest_asset_entry(
        &mut self,
        ns: &str,
        rel_slash: &str,
        source: AssetSource,
        eager_bytes: Option<&[u8]>,
    ) {
        if let Some(sub) = rel_slash.strip_prefix("display/guns/").and_then(|s| s.strip_suffix(".json")) {
            if let Some(bytes) = eager_bytes
                && let Ok(text) = std::str::from_utf8(bytes)
                && let Ok(display) = from_jsonc_str::<GunDisplay>(text)
                && let Ok(id) = ResourceId::new(ns, sub)
            {
                self.gun_displays.insert(id, std::sync::Arc::new(display));
            }
            return;
        }
        if let Some(sub) = rel_slash.strip_prefix("display/ammo/").and_then(|s| s.strip_suffix(".json")) {
            if let Some(bytes) = eager_bytes
                && let Ok(text) = std::str::from_utf8(bytes)
                && let Ok(display) = from_jsonc_str::<AmmoDisplay>(text)
                && let Ok(id) = ResourceId::new(ns, sub)
            {
                self.ammo_displays.insert(id, display);
            }
            return;
        }
        if let Some(sub) = rel_slash
            .strip_prefix("display/attachments/")
            .and_then(|s| s.strip_suffix(".json"))
        {
            if let Some(bytes) = eager_bytes
                && let Ok(text) = std::str::from_utf8(bytes)
                && let Ok(display) = from_jsonc_str::<AttachmentDisplay>(text)
                && let Ok(id) = ResourceId::new(ns, sub)
            {
                self.attachment_displays.insert(id, display);
            }
            return;
        }
        if let Some(stem) = rel_slash
            .strip_prefix("particle_definitions/")
            .and_then(|s| s.strip_suffix(".particle.json"))
        {
            if let Some(bytes) = eager_bytes
                && let Ok(text) = std::str::from_utf8(bytes)
            {
                self.particle_defs.insert(stem.to_owned(), text.to_owned());
            }
            return;
        }
        if let Some(sub) = rel_slash.strip_prefix("scripts/").and_then(|s| s.strip_suffix(".lua")) {
            if let Some(bytes) = eager_bytes
                && let Ok(text) = std::str::from_utf8(bytes)
                && let Ok(id) = ResourceId::new(ns, sub)
            {
                self.scripts.insert(id, text.to_owned());
            }
            return;
        }
        if let Some(sub) = rel_slash.strip_prefix("geo_models/").and_then(|s| s.strip_suffix(".json")) {
            if let Ok(id) = ResourceId::new(ns, sub) {
                self.geo_sources.insert(id, source);
            }
            return;
        }
        if let Some(sub) = rel_slash
            .strip_prefix("animations/")
            .and_then(|s| s.strip_suffix(".animation.json"))
        {
            if let Ok(id) = ResourceId::new(ns, sub) {
                self.anim_sources.insert(id, source);
            }
            return;
        }
        if let Some(sub) = rel_slash.strip_prefix("textures/").and_then(|s| s.strip_suffix(".png")) {
            if let Ok(id) = ResourceId::new(ns, sub) {
                self.texture_sources.insert(id, source);
            }
            return;
        }
        if let Some(sub) = rel_slash.strip_prefix("tacz_sounds/").and_then(|s| s.strip_suffix(".ogg")) {
            if let Ok(id) = ResourceId::new(ns, sub) {
                self.sound_sources.insert(id, source);
            }
        }
    }

    /// Resolves a gun's display config using [`GunPackStore`] (`GunIndex.display`),
    /// normalizing `*_data` gun ids and falling back to `<base>_display` if needed.
    pub fn resolve_gun_display<'a>(
        &'a self,
        store: &GunPackStore,
        gun_id: &ResourceId,
    ) -> Option<&'a std::sync::Arc<GunDisplay>> {
        if let Some(display_id) = store.get_gun_display_id(gun_id)
            && let Some(disp) = self.gun_displays.get(display_id)
        {
            return Some(disp);
        }
        let base = gun_id.path().strip_suffix("_data").unwrap_or(gun_id.path());
        if let Ok(fallback_disp) = ResourceId::new(gun_id.namespace(), &format!("{base}_display"))
            && let Some(disp) = self.gun_displays.get(&fallback_disp)
        {
            return Some(disp);
        }
        None
    }

    /// Reads raw UTF-8 JSONC text for a Bedrock `.geo.json` model id.
    pub fn read_geo_json(&self, id: &ResourceId) -> Option<String> {
        let bytes = self.geo_sources.get(id)?.read_bytes()?;
        String::from_utf8(bytes).ok()
    }

    /// Reads raw UTF-8 JSONC text for a Bedrock `.animation.json` file id.
    pub fn read_animation_json(&self, id: &ResourceId) -> Option<String> {
        let bytes = self.anim_sources.get(id)?.read_bytes()?;
        String::from_utf8(bytes).ok()
    }

    /// Lazily decodes and caches a gunpack PNG texture.
    pub fn get_texture(&mut self, id: &ResourceId) -> Option<&DecodedTexture> {
        if !self.texture_cache.contains_key(id) {
            let bytes = self.texture_sources.get(id)?.read_bytes()?;
            let decoded = DecodedTexture::decode_png(&bytes).ok()?;
            self.texture_cache.insert(id.clone(), decoded);
        }
        self.texture_cache.get(id)
    }

    /// Lazily reads and caches raw `.ogg` sound bytes from `assets/<ns>/tacz_sounds/`.
    pub fn get_sound_bytes(&mut self, id: &ResourceId) -> Option<&[u8]> {
        if !self.sound_cache.contains_key(id) {
            let bytes = self.sound_sources.get(id)?.read_bytes()?;
            self.sound_cache.insert(id.clone(), bytes);
        }
        self.sound_cache.get(id).map(|v| v.as_slice())
    }

    /// Lazily decodes and caches interleaved `i16` PCM samples from a gunpack `.ogg` sound.
    pub fn get_decoded_sound(&mut self, id: &ResourceId) -> Option<&DecodedSound> {
        if !self.decoded_sound_cache.contains_key(id) {
            let bytes = self.get_sound_bytes(id)?.to_vec();
            let mut reader = match OggStreamReader::new(Cursor::new(bytes)) {
                Ok(r) => r,
                Err(e) => {
                    log::warn!("[tacz] failed to open ogg sound '{id}': {e}");
                    return None;
                }
            };
            let channels = reader.ident_hdr.audio_channels as u16;
            let sample_rate = reader.ident_hdr.audio_sample_rate;
            if !(1..=2).contains(&channels) || !(8000..=192000).contains(&sample_rate) {
                log::warn!(
                    "[tacz] unsupported ogg format for '{id}': channels={channels}, rate={sample_rate}"
                );
                return None;
            }
            let mut samples = Vec::new();
            loop {
                match reader.read_dec_packet_itl() {
                    Ok(Some(pkt)) => {
                        samples.extend_from_slice(&pkt);
                        if samples.len() > 28_800_000 {
                            samples.truncate(28_800_000);
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        log::warn!("[tacz] ogg decode error for '{id}': {e}");
                        break;
                    }
                }
            }
            if samples.is_empty() {
                log::warn!("[tacz] decoded ogg sound '{id}' has 0 samples");
                return None;
            }
            self.decoded_sound_cache.insert(
                id.clone(),
                DecodedSound {
                    samples,
                    sample_rate,
                    channels,
                },
            );
        }
        self.decoded_sound_cache.get(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gun_display_jsonc_with_string_and_object_sounds() {
        let src = r#"{
            // comment
            "model": "tacz:gun/ak47_geo",
            "texture": "tacz:gun/uv/ak47",
            "hud": "tacz:gun/hud/ak47",
            "ammo_count_style": "percent",
            "iron_zoom": 1.33,
            "sounds": {
                "shoot": "tacz:ak47/ak47_shoot",
                "reload_empty": {
                    "id": "tacz:ak47/ak47_reload_empty",
                    "volume": 0.85,
                    "pitch": 1.05
                }
            }
        }"#;
        let disp: GunDisplay = from_jsonc_str(src).expect("should parse GunDisplay");
        assert_eq!(disp.model.unwrap().to_string(), "tacz:gun/ak47_geo");
        assert_eq!(disp.ammo_count_style, AmmoCountStyle::Percent);
        assert!((disp.iron_zoom - 1.33).abs() < 1e-4);
        assert_eq!(disp.transform.scale.thirdperson, [0.6, 0.6, 0.6]);
        assert_eq!(disp.sounds["shoot"].id.to_string(), "tacz:ak47/ak47_shoot");
        assert!((disp.sounds["reload_empty"].volume - 0.85).abs() < 1e-4);
    }

    #[test]
    fn parses_thirdperson_transform_scale() {
        let src = r#"{
            "transform": {
                "scale": {
                    "thirdperson": [0.75, 0.75, 0.75],
                    "ground": [0.5, 0.5, 0.5],
                    "fixed": [1.1, 1.1, 1.1]
                }
            }
        }"#;
        let disp: GunDisplay = from_jsonc_str(src).expect("should parse transform scale");
        assert_eq!(disp.transform.scale.thirdperson, [0.75, 0.75, 0.75]);
        assert_eq!(disp.transform.scale.ground, [0.5, 0.5, 0.5]);
        assert_eq!(disp.transform.scale.fixed, [1.1, 1.1, 1.1]);
    }

    #[test]
    fn parses_muzzle_flash_smoke_directions_and_legacy_fields() {
        let renew_src = r#"{
            "muzzle_flash": {
                "type": "renew",
                "texture": "tacz:flash/common_muzzle_flash",
                "scale": 0.65,
                "smoke_scale": 1.25,
                "initial_speed_scale": 1.5,
                "smoke_directions": [
                    { "plane_angle": 40, "out_angle": 0 },
                    { "plane_angle": -40, "out_angle": 5 }
                ],
                "smoke_spread_angle": 12
            }
        }"#;
        let disp: GunDisplay = from_jsonc_str(renew_src).expect("should parse renew muzzle_flash");
        let mf = disp.muzzle_flash.expect("muzzle_flash present");
        assert_eq!(mf.smoke_directions.len(), 2);
        assert_eq!(mf.smoke_directions[0].plane_angle, 40.0);
        assert_eq!(mf.smoke_directions[1].out_angle, 5.0);
        assert_eq!(mf.smoke_spread_angle, Some(12.0));
        assert_eq!(mf.smoke_direction, None);
        assert_eq!(mf.smoke_spread, None);

        let legacy_src = r#"{
            "muzzle_flash": {
                "smoke_direction": [0.0, 0.2, -1.0],
                "smoke_spread": 0.35
            }
        }"#;
        let legacy: GunDisplay = from_jsonc_str(legacy_src).expect("should parse legacy smoke");
        let mf_leg = legacy.muzzle_flash.expect("muzzle_flash present");
        assert_eq!(mf_leg.smoke_direction, Some([0.0, 0.2, -1.0]));
        assert_eq!(mf_leg.smoke_spread, Some(0.35));
    }

    #[test]
    fn loads_zip_scripts_particles_and_overlay_assets() {
        use std::io::Write;
        let root = std::env::temp_dir().join(format!("tacz_asset_zip_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let zip_path = root.join("01_pack.zip");
        let file = File::create(&zip_path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();

        zip.start_file("Pack\\gunpack.meta.json", opts).unwrap();
        zip.write_all(
            br#"{
                "namespace": "demo",
                "dependencies": { "minecraft": "[1.21.1]" },
                "overlays": { "entries": [{ "directory": "compat_1_21_1", "minecraft": "[1.21.1]" }] }
            }"#,
        )
        .unwrap();
        zip.start_file("Pack\\assets\\demo\\scripts\\sm.lua", opts).unwrap();
        zip.write_all(b"return { base = true }").unwrap();
        zip.start_file("Pack\\compat_1_21_1\\assets\\demo\\scripts\\sm.lua", opts)
            .unwrap();
        zip.write_all(b"return { overlay = true }").unwrap();
        zip.start_file("Pack\\assets\\demo\\particle_definitions\\muzzle.particle.json", opts)
            .unwrap();
        zip.write_all(br#"{"format_version":"1.10.0"}"#).unwrap();
        zip.finish().unwrap();

        let mut store = ClientAssetStore::default();
        store.load_from_dir(&root);
        assert_eq!(
            store.scripts.get(&ResourceId::parse("demo:sm").unwrap()).map(String::as_str),
            Some("return { overlay = true }"),
        );
        assert_eq!(
            store.particle_defs.get("muzzle").map(String::as_str),
            Some(r#"{"format_version":"1.10.0"}"#),
        );
        let _ = fs::remove_dir_all(&root);
    }
}
