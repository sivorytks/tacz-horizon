//! Command registration and client-to-server helper senders extracted from `lib.rs`.

use std::collections::BTreeMap;

use mod_api::{
    BlockUpdateFlags, ClientHost, Command, CommandArgumentValue, CommandSource, Compound, Flow,
    GameMode, Hand, PayloadBytes, PayloadId, PlayerRef, RegisterCommandsEvent, RunModCommandEvent,
    ServerHost, Tag, Text, encode_payload,
};

use crate::config;
use crate::gun_fsm::item_state::{GunItemState, convert_legacy_stack};
use crate::gunpack::store::GunPackStore;
use crate::network::sync_packets::{ClientMessageStorage, ID_C2S_STORAGE};
use crate::props::BLOCK_GUN_PEGBOARD;
use crate::runtime::TaczRuntime;

pub(crate) fn register_commands(event: &mut RegisterCommandsEvent<'_>) {
    event.commands.push(Command::op("tacz download_default", 2));
    event.commands.push(Command::op("tacz reload", 2));
    event.commands.push(Command::op("tacz list_pack", 2));
    event.commands.push(Command::op("tacz attachment_lock <enabled:boolean>", 2));
    event.commands.push(Command::op("tacz dummy_ammo <amount:integer>", 2));
    event.commands.push(Command::op("tacz hide_tooltip_part <mask:integer>", 2));
    event.commands.push(Command::op("tacz config [key:word] [state:boolean]", 2));
    event.commands.push(Command::op("tacz debug [enable:boolean]", 2));
    event.commands.push(Command::op("tacz convert", 2));
    event.commands.push(Command::op("tacz universal_convert [mode:word]", 2));
    event.commands.push(Command::op("tacz overwrite <enable:boolean>", 2));
    event
        .commands
        .push(Command::op("tacz pegboard_stress <count:integer> [mode:word] [pos:block_pos]", 2));
}

fn source_player(source: &CommandSource) -> Option<PlayerRef> {
    match source {
        CommandSource::Player { player, .. } => Some(*player),
        _ => None,
    }
}

fn has_op_level_2(source: &CommandSource) -> bool {
    match source {
        CommandSource::Player { permission, .. } | CommandSource::Console { permission } => {
            permission.level() >= 2
        }
        _ => false,
    }
}

#[allow(dead_code)]
fn has_op_or_creative(host: &dyn ServerHost, source: &CommandSource) -> bool {
    match source {
        CommandSource::Player { player, permission } => {
            permission.level() >= 2 || player.game_mode(host) == Some(GameMode::Creative)
        }
        CommandSource::Console { permission } => permission.level() >= 2,
        _ => false,
    }
}

fn arg_bool(event: &RunModCommandEvent<'_>, name: &str) -> Option<bool> {
    match event.command.argument(name)? {
        CommandArgumentValue::Boolean(v) => Some(*v),
        _ => None,
    }
}

fn arg_int(event: &RunModCommandEvent<'_>, name: &str) -> Option<i32> {
    match event.command.argument(name)? {
        CommandArgumentValue::Integer(v) => Some(*v),
        _ => None,
    }
}

fn arg_word<'a>(event: &'a RunModCommandEvent<'_>, name: &str) -> Option<&'a str> {
    match event.command.argument(name)? {
        CommandArgumentValue::String(s) => Some(s.as_str()),
        _ => None,
    }
}

fn arg_pos(event: &RunModCommandEvent<'_>, name: &str) -> Option<[i32; 3]> {
    match event.command.argument(name)? {
        CommandArgumentValue::BlockPos(p) => Some(*p),
        _ => None,
    }
}

/// Formats a summary of loaded gunpacks grouped by namespace.
pub(crate) fn format_pack_list(store: &GunPackStore) -> String {
    if store.guns_index.is_empty()
        && store.ammo_index.is_empty()
        && store.attachments_index.is_empty()
    {
        return "[TaCZ] Ганпаки не загружены.".to_owned();
    }
    let mut packs: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
    for id in store.guns_index.keys() {
        packs.entry(id.namespace().to_owned()).or_default().0 += 1;
    }
    for id in store.ammo_index.keys() {
        packs.entry(id.namespace().to_owned()).or_default().1 += 1;
    }
    for id in store.attachments_index.keys() {
        packs.entry(id.namespace().to_owned()).or_default().2 += 1;
    }
    let mut lines = Vec::with_capacity(packs.len() + 1);
    lines.push(format!("[TaCZ] Загружено паков: {} (рецептов: {})", packs.len(), store.recipes.len()));
    for (ns, (guns, ammo, att)) in packs {
        lines.push(format!("  - {ns}: стволов={guns}, патронов={ammo}, обвесов={att}"));
    }
    lines.join("\n")
}

/// Formats debug diagnostic details for a [`GunItemState`].
pub(crate) fn format_gun_debug(state: &GunItemState, store: &GunPackStore) -> String {
    let max_ammo = store.get_gun_data(&state.gun_id).map(|g| g.ammo_amount).unwrap_or(0);
    let atts: Vec<String> = state
        .attachments
        .iter()
        .map(|(slot, a)| {
            let v = if a.is_virtual { "(virtual)" } else { "" };
            format!("{slot:?}={}{v}", a.attachment_id)
        })
        .collect();
    format!(
        "[TaCZ Debug] mode={} | gun={} | fire={:?} | ammo={}/{} (barrel={}) | dummy={}/{} | lock={} | hide_tooltip=0x{:X} | heat={:.1} (over={}) | exp={} | atts=[{}]",
        if config::DEBUG_MODE.get() { "ON" } else { "OFF" },
        state.gun_id,
        state.fire_mode,
        state.ammo_count,
        max_ammo,
        state.has_bullet_in_barrel,
        state.dummy_ammo,
        state.max_dummy_ammo,
        state.attachment_lock,
        state.hide_tooltip_part,
        state.heat_amount,
        state.overheated,
        state.level_exp,
        atts.join(", "),
    )
}

fn mutate_held_gun(
    runtime: &TaczRuntime,
    host: &mut dyn ServerHost,
    source: &CommandSource,
    f: impl FnOnce(&mut GunItemState) -> String,
) -> String {
    let Some(player) = source_player(source) else {
        return "[TaCZ] Команда доступна только игроку.".to_owned();
    };
    let Some(living) = host.living(player.entity()) else {
        return "[TaCZ] Сущность игрока недоступна.".to_owned();
    };
    let Some(mut stack) = living.hand_item(host, Hand::Main) else {
        return "[TaCZ] В основной руке нет предмета.".to_owned();
    };
    let Some(mut state) = GunItemState::read_from_stack(&stack) else {
        return "[TaCZ] В основной руке должно быть оружие TaCZ.".to_owned();
    };
    let msg = f(&mut state);
    let store = runtime.store.load_full();
    let max_ammo = store.get_gun_data(&state.gun_id).map(|g| g.ammo_amount).unwrap_or(0);
    state.write_to_stack(Some(&*host), &mut stack, max_ammo);
    let _ = living.set_hand_item(host, Hand::Main, Some(stack));
    msg
}

pub(crate) fn handle_mod_command(
    runtime: &TaczRuntime,
    host: &mut dyn ServerHost,
    event: &mut RunModCommandEvent<'_>,
) -> Flow {
    if event.command.literals.len() != 2 || event.command.literals[0] != "tacz" {
        return Flow::Continue;
    }
    let tacz_dir = host.instance_dir().join("tacz");
    let msg = match event.command.literals[1].as_str() {
        "download_default" => {
            let store = runtime.store.load_full();
            if store.guns_index.is_empty() {
                let dir_clone = tacz_dir.clone();
                let started = crate::gunpack::installer::spawn_background_install(dir_clone, move |res| {
                    match res {
                        Ok(crate::gunpack::installer::InstallOutcome::AlreadyPresent) => {
                            log::info!("[tacz] Default gunpack already present.");
                        }
                        Ok(crate::gunpack::installer::InstallOutcome::Installed { files, source_label }) => {
                            log::info!("[tacz] Installed tacz_default_gun ({files} files) from {source_label}.");
                        }
                        Err(err) => {
                            log::warn!("[tacz] /tacz download_default failed: {err}");
                        }
                    }
                });
                if started {
                    format!(
                        "[TaCZ] Запущена автоматическая установка tacz_default_gun в '{}'. Ганпак подгрузится автоматически через несколько секунд (для принудительного обновления: /tacz reload и F3+T).",
                        tacz_dir.display(),
                    )
                } else {
                    "[TaCZ] Установка стандартного ганпака уже выполняется в фоне...".to_owned()
                }
            } else {
                format!(
                    "[TaCZ] Загружено стволов: {} из '{}'.",
                    store.guns_index.len(),
                    tacz_dir.display(),
                )
            }
        }
        "reload" => {
            let guns = runtime.reload_gunpacks(&tacz_dir);
            let store = runtime.store.load_full();
            format!(
                "[TaCZ] Перезагружено из '{}': стволов={}, патронов={}, обвесов={}, рецептов={}.",
                tacz_dir.display(),
                guns,
                store.ammo_index.len(),
                store.attachments_index.len(),
                store.recipes.len(),
            )
        }
        "list_pack" => {
            let store = runtime.store.load_full();
            format_pack_list(&store)
        }
        "attachment_lock" => {
            let enabled = arg_bool(event, "enabled").unwrap_or(true);
            mutate_held_gun(runtime, host, event.source, |state| {
                state.attachment_lock = enabled;
                format!(
                    "[TaCZ] Блокировка обвесов для {}: {}.",
                    state.gun_id,
                    if enabled { "ВКЛ" } else { "ВЫКЛ" }
                )
            })
        }
        "dummy_ammo" => {
            let amount = arg_int(event, "amount").unwrap_or(0).max(0) as u32;
            mutate_held_gun(runtime, host, event.source, |state| {
                state.dummy_ammo = amount;
                if state.max_dummy_ammo < amount {
                    state.max_dummy_ammo = amount;
                }
                format!(
                    "[TaCZ] Фиктивный резерв патронов для {} установлен: {amount}.",
                    state.gun_id
                )
            })
        }
        "hide_tooltip_part" => {
            let mask = arg_int(event, "mask").unwrap_or(0).max(0) as u32;
            mutate_held_gun(runtime, host, event.source, |state| {
                state.hide_tooltip_part = mask;
                format!(
                    "[TaCZ] Маска скрытия тултипа для {} установлена: 0x{mask:X} ({mask}).",
                    state.gun_id
                )
            })
        }
        "config" => {
            let key = arg_word(event, "key");
            let state = arg_bool(event, "state");
            match (key, state) {
                (None, _) => {
                    let items: Vec<String> = config::list_flags()
                        .into_iter()
                        .map(|(k, v)| format!("{k}={v}"))
                        .collect();
                    format!("[TaCZ Config] {}", items.join(", "))
                }
                (Some(k), None) => match config::find_flag(k) {
                    Some(f) => format!("[TaCZ Config] {} = {}", f.key, f.get()),
                    None => format!("[TaCZ Config] Неизвестный ключ '{k}'."),
                },
                (Some(k), Some(v)) => match config::set_flag_by_key(k, v) {
                    Some(canonical) => format!(
                        "[TaCZ Config] {canonical} -> {}",
                        if v { "enabled" } else { "disabled" }
                    ),
                    None => format!("[TaCZ Config] Неизвестный ключ '{k}'."),
                },
            }
        }
        "debug" => {
            if let Some(enable) = arg_bool(event, "enable") {
                config::set_flag_by_key("debug_mode", enable);
            }
            let store = runtime.store.load_full();
            let held_diag = source_player(event.source)
                .and_then(|p| host.living(p.entity()))
                .and_then(|l| l.hand_item(host, Hand::Main))
                .and_then(|st| GunItemState::read_from_stack(&st))
                .map(|gs| format_gun_debug(&gs, &store));
            held_diag.unwrap_or_else(|| {
                format!(
                    "TacZ Debug Mode is Turn {}",
                    if config::DEBUG_MODE.get() { "On" } else { "Off" }
                )
            })
        }
        "convert" => {
            let Some(player) = source_player(event.source) else {
                return Flow::Cancel;
            };
            let Some(living) = host.living(player.entity()) else {
                return Flow::Cancel;
            };
            let Some(mut stack) = living.hand_item(host, Hand::Main) else {
                let _ = host.commands().feedback(Text::literal("[TaCZ] В основной руке нет предмета."));
                return Flow::Cancel;
            };
            match convert_legacy_stack(Some(&*host), &mut stack) {
                Some(desc) => {
                    let _ = living.set_hand_item(host, Hand::Main, Some(stack));
                    format!("[TaCZ] Конвертирован предмет: {desc}.")
                }
                None => "[TaCZ] Предмет уже в актуальном формате 1.21.1 или не является устаревшим TaCZ-предметом.".to_owned(),
            }
        }
        "universal_convert" => {
            let mode = arg_word(event, "mode").unwrap_or("convert");
            let check_only = mode.eq_ignore_ascii_case("check");
            let Some(player) = source_player(event.source) else {
                let _ = host.commands().feedback(Text::literal("[TaCZ] Команда доступна только игроку."));
                return Flow::Cancel;
            };
            let slots = player.inventory_slots(host).unwrap_or_default();
            let mut converted = 0usize;
            for (slot, mut stack) in slots {
                if let Some(_desc) = convert_legacy_stack(Some(&*host), &mut stack) {
                    converted += 1;
                    if !check_only {
                        let _ = player.set_inventory_slot(host, slot, Some(stack));
                    }
                }
            }
            if check_only {
                format!("[TaCZ UniversalConvert] Проверка завершена: найдено устаревших предметов: {converted}.")
            } else {
                format!("[TaCZ UniversalConvert] Конвертировано предметов в инвентаре: {converted}.")
            }
        }
        "overwrite" => {
            if !has_op_level_2(event.source) {
                "[TaCZ] Недостаточно прав (требуется OP 2+).".to_owned()
            } else {
                let enable = arg_bool(event, "enable").unwrap_or(false);
                config::set_flag_by_key("overwrite_pack", enable);
                format!(
                    "[TaCZ] Перезапись данных ганпаков (overwrite): {}.",
                    if enable { "ВКЛ" } else { "ВЫКЛ" }
                )
            }
        }
        "pegboard_stress" => {
            if !has_op_level_2(event.source) {
                "[TaCZ] Недостаточно прав (требуется OP 2+).".to_owned()
            } else {
                let count = arg_int(event, "count").unwrap_or(1).clamp(1, 64) as usize;
                let mode = arg_word(event, "mode").unwrap_or("different");
                let same = mode.eq_ignore_ascii_case("same");
                let store = runtime.store.load_full();
                let gun_ids: Vec<String> = store.guns_index.keys().map(ToString::to_string).collect();
                if gun_ids.is_empty() {
                    "[TaCZ PegboardStress] Нет загруженных стволов для теста.".to_owned()
                } else {
                    let base_pos = arg_pos(event, "pos").unwrap_or([
                        event.command.position[0].floor() as i32,
                        event.command.position[1].floor() as i32,
                        event.command.position[2].floor() as i32,
                    ]);
                    let level = source_player(event.source).and_then(|p| p.entity().level(host));
                    let mut placed = 0usize;
                    if let (Some(level), Some(state_id)) = (
                        level,
                        host.block_state_id(&format!("{BLOCK_GUN_PEGBOARD}[facing=south,dyed=false]")),
                    ) {
                        for i in 0..count {
                            let target = [base_pos[0] + i as i32, base_pos[1], base_pos[2]];
                            if level
                                .set_block(
                                    host,
                                    target,
                                    state_id,
                                    BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS,
                                )
                                .is_ok()
                            {
                                if let Some(be) = host.block_entity(level, target) {
                                    let gun_id = if same {
                                        &gun_ids[0]
                                    } else {
                                        &gun_ids[i % gun_ids.len()]
                                    };
                                    let mut nbt = Compound::new();
                                    nbt.insert("DisplayedGunId".into(), Tag::String(gun_id.as_str().into()));
                                    let _ = be.merge_data(host, nbt);
                                }
                                placed += 1;
                            }
                        }
                    }
                    format!(
                        "[TaCZ PegboardStress] Размещено стоек: {placed}/{count} (mode={}, origin={:?}).",
                        if same { "same" } else { "different" },
                        base_pos
                    )
                }
            }
        }
        _ => return Flow::Continue,
    };
    let _ = host.commands().feedback(Text::literal(msg));
    Flow::Cancel
}

pub(crate) fn send_storage(host: &dyn ClientHost, pos: [i32; 3], op: u8, slot: usize, ammo_id: String) {
    let packet = ClientMessageStorage {
        x: pos[0],
        y: pos[1],
        z: pos[2],
        op: i32::from(op),
        slot: slot as i32,
        ammo_id,
    };
    if let Ok(bytes) = encode_payload(&packet, 4096) {
        let _ = host.queue_payload_to_server(&PayloadId(ID_C2S_STORAGE.into()), PayloadBytes(bytes));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gunpack::ResourceId;
    use crate::gunpack::gun_data::{FireMode, GunIndex};

    #[test]
    fn config_command_flags_toggle_case_insensitively() {
        assert_eq!(config::set_flag_by_key("debug_mode", true), Some("debug_mode"));
        assert!(config::DEBUG_MODE.get());
        assert_eq!(
            config::set_flag_by_key("defaulttablelimit", true),
            Some("defaultTableLimit")
        );
        assert!(config::DEFAULT_TABLE_LIMIT.get());
        assert_eq!(config::set_flag_by_key("overwrite_pack", true), Some("overwrite_pack"));
        assert!(config::OVERWRITE_PACK.get());
        assert_eq!(config::set_flag_by_key("nonexistent_key", true), None);
        // Reset mutated global flags so other tests see defaults.
        config::set_flag_by_key("debug_mode", false);
        config::set_flag_by_key("defaultTableLimit", false);
        config::set_flag_by_key("overwrite_pack", false);
    }

    #[test]
    fn format_pack_list_groups_by_namespace_and_debug_formats_state() {
        let mut store = GunPackStore::default();
        let empty = format_pack_list(&store);
        assert!(empty.contains("не загружены"));

        let ak = ResourceId::parse("tacz:ak47").unwrap();
        let ak_data = ResourceId::parse("tacz:ak47_data").unwrap();
        let ak_disp = ResourceId::parse("tacz:ak47_display").unwrap();
        store.guns_index.insert(
            ak.clone(),
            GunIndex {
                name: "AK-47".into(),
                display: ak_disp,
                data: ak_data,
                tooltip: None,
                gun_type: "rifle".into(),
                item_type: "modern_kinetic".into(),
                sort: 1,
            },
        );
        let listed = format_pack_list(&store);
        assert!(listed.contains("tacz: стволов=1"));

        let mut state = GunItemState {
            gun_id: ak,
            display_id: None,
            fire_mode: FireMode::Auto,
            ammo_count: 25,
            has_bullet_in_barrel: true,
            dummy_ammo: 100,
            max_dummy_ammo: 100,
            attachments: BTreeMap::new(),
            attachment_lock: true,
            hide_tooltip_part: 0x5,
            laser_color: None,
            heat_amount: 12.5,
            overheated: false,
            level_exp: 42,
        };
        let dbg = format_gun_debug(&state, &store);
        assert!(dbg.contains("gun=tacz:ak47"));
        assert!(dbg.contains("dummy=100/100"));
        assert!(dbg.contains("lock=true"));
        assert!(dbg.contains("hide_tooltip=0x5"));
        state.attachment_lock = false;
        assert!(format_gun_debug(&state, &store).contains("lock=false"));
    }
}
