use std::cmp::Ordering;

use anyhow::Result;
use heronite_i18n::{n_, trc};

use crate::json_store;
use crate::models::{CompletionStatus, LocalGameMeta, LocalMetaFile, StatusesFile};
use crate::num::JsNum;
use crate::paths::DataPaths;
use crate::text::locale_cmp;

/// Slug id of the group collecting games whose status id is unknown.
pub const UNKNOWN_GROUP_ID: &str = "ungrouped";

/// Default hex colour used for custom or unknown status slugs.
pub const FALLBACK_STATUS_COLOR: &str = "#e5e7eb";

/// `STATUS_COLORS` of `statusColors.ts` (`None` for an unknown slug, like the
/// `undefined` the TS produces).
pub fn status_color(slug: &str) -> Option<&'static str> {
    Some(match slug {
        "playing" => "#3ecf8e",
        "plan-to-play" => "#6cb6ff",
        "on-hold" => "#f0a202",
        "played" => "#8b9cff",
        "endless" => "#2ec4b6",
        "beaten" => "#f4d35e",
        "completed" => "#c084fc",
        "abandoned" => "#9aa0a6",
        "not-played" => "#6b7280",
        "custom" => FALLBACK_STATUS_COLOR,
        _ => return None,
    })
}

/// Normalizes a custom `#rrggbb` colour, returning `None` if missing or invalid.
pub fn normalize_status_color(color: Option<&str>) -> Option<String> {
    let trimmed = color?.trim();
    crate::smart_groups::is_hex_colour(trimmed).then(|| trimmed.to_ascii_lowercase())
}

/// The custom `#rrggbb` colour set on `status`, if valid.
pub fn custom_status_color(status: &CompletionStatus) -> Option<String> {
    normalize_status_color(status.color.as_deref())
}

/// Effective `#rrggbb` colour of `status`: its custom colour when set and
/// valid, otherwise the built-in colour for its slug.
pub fn status_color_of(status: &CompletionStatus) -> Option<String> {
    custom_status_color(status).or_else(|| status_color(&status.slug).map(str::to_owned))
}

fn status(id: &str, name: &str, slug: &str, order: i64) -> CompletionStatus {
    CompletionStatus {
        id: id.into(),
        name: name.into(),
        slug: slug.into(),
        sort_order: JsNum(order as f64),
        color: None,
        playnite_id: None,
        playnite_ids: None,
        extra: Default::default(),
    }
}

/// The statuses of a fresh install. Same ids and slugs as Heronite's
/// `DEFAULT_STATUSES` (so its colours and Playnite mapping apply), in this
/// app's own order.
pub fn default_statuses() -> Vec<CompletionStatus> {
    vec![
        status("beaten", n_!("Beaten"), "beaten", 10),
        status("playing", n_!("Playing"), "playing", 20),
        status("endless", n_!("On Going"), "endless", 30),
        status("plan-to-play", n_!("Plan to Play"), "plan-to-play", 40),
        status("played", n_!("Played"), "played", 50),
        status("on-hold", n_!("On Hold"), "on-hold", 60),
        status("not-played", n_!("Not Played"), "not-played", 70),
        status("completed", n_!("Completed"), "completed", 80),
        status("abandoned", n_!("Abandoned"), "abandoned", 90),
    ]
}

/// A status name as shown: the default ones follow the interface language,
/// the ones the user typed stay as they are.
pub fn status_label(name: &str) -> &str {
    match name {
        // These words also label playtime, running games and totals across games.
        "Beaten" => trc!("status", "Beaten"),
        "Playing" => trc!("status", "Playing"),
        "Played" => trc!("status", "Played"),
        "Abandoned" => trc!("status", "Abandoned"),
        "On Going" | "Plan to Play" | "On Hold" | "Not Played" | "Completed" => heronite_i18n::tr(name),
        _ => name,
    }
}

fn normalize_status_name(name: &str) -> String {
    // Turkish `ı` is `i` (an upper-case `I` lowers to `i`).
    normalize_with(&name.replace('ı', "i"), char::is_alphanumeric)
}

fn normalize_with(name: &str, word: fn(char) -> bool) -> String {
    // Composed again after the accents go: a kana's voicing mark (`プ`) is
    // part of its letter, not a separator.
    let stripped: String =
        crate::text::nfc_chars(crate::text::nfd_chars(name).filter(|c| !('\u{0300}'..='\u{036f}').contains(c))).collect();
    // /^\d+\s*[.)-]?\s*/
    let digits = stripped.bytes().take_while(u8::is_ascii_digit).count();
    let mut rest = stripped.as_str();
    if digits > 0 {
        rest = rest[digits..].trim_start();
        if let Some(r) = rest.strip_prefix(['.', ')', '-']) {
            rest = r.trim_start();
        }
    }
    let lowered = rest.to_lowercase();
    lowered.split(|c: char| !word(c)).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")
}

pub fn slug_from_status_name(name: &str) -> &'static str {
    match normalize_status_name(name).as_str() {
        "playing"
        | "currently playing"
        | "jogando"
        | "jugando"
        | "en cours"
        | "en train de jouer"
        | "spiele gerade"
        | "am spielen"
        | "spielend"
        | "sto giocando"
        | "in gioco"
        | "in corso"
        | "gram"
        | "w trakcie"
        | "граю"
        | "играю"
        | "сеичас играю"
        | "в процессе"
        | "正在玩"
        | "在玩"
        | "游玩中"
        | "遊玩中"
        | "进行中"
        | "進行中"
        | "oynaniyor"
        | "oynuyorum"
        | "プレイ中" => "playing",
        "plan to play"
        | "planned"
        | "backlog"
        | "planejo jogar"
        | "planejado"
        | "quero jogar"
        | "planeo jugar"
        | "planeado"
        | "por jugar"
        | "pendiente"
        | "prevu"
        | "a jouer"
        | "prevu de jouer"
        | "geplant"
        | "spielen geplant"
        | "da giocare"
        | "pianificato"
        | "planowane"
        | "zaplanowane"
        | "планирую"
        | "у планах"
        | "в планах"
        | "запланировано"
        | "计划游玩"
        | "計劃遊玩"
        | "想玩"
        | "待玩"
        | "oynanacak"
        | "oynamayi planliyorum"
        | "planlandi"
        | "プレイ予定"
        | "積みゲー" => "plan-to-play",
        "on hold"
        | "paused"
        | "em espera"
        | "em pausa"
        | "en espera"
        | "en pausa"
        | "en attente"
        | "en pause"
        | "pausiert"
        | "auf eis gelegt"
        | "in attesa"
        | "in pausa"
        | "in sospeso"
        | "wstrzymane"
        | "призупинено"
        | "отложено"
        | "отложена"
        | "на паузе"
        | "搁置"
        | "擱置"
        | "暂停"
        | "暫停"
        | "beklemede"
        | "ara verildi"
        | "保留"
        | "中断" => "on-hold",
        "played" | "jogado" | "jugado" | "joue" | "gespielt" | "giocato" | "grane" | "grano" | "зіграно" | "играл" | "сыграно"
        | "наиграна" | "玩过" | "玩過" | "已玩" | "已游玩" | "已遊玩" | "oynandi" | "oynadim" | "プレイ済み" | "プレイした" => {
            "played"
        }
        "endless"
        | "continuous"
        | "on going"
        | "ongoing"
        | "aendless"
        | "uso continuo"
        | "sin fin"
        | "infinito"
        | "sans fin"
        | "endlos"
        | "fortlaufend"
        | "senza fine"
        | "niekonczace sie"
        | "без кінця"
        | "бесконечная"
        | "долгоиграющая"
        | "бесконечно"
        | "无尽"
        | "無盡"
        | "sonsuz"
        | "surekli"
        | "エンドレス" => "endless",
        "beaten" | "finished" | "zerei" | "zerado" | "terminado" | "superado" | "termine" | "battu" | "fini" | "durchgespielt"
        | "beendet" | "geschafft" | "battuto" | "finito" | "pokonane" | "ukonczone" | "проидено" | "проидена" | "已通关" | "已通關"
        | "通关" | "通關" | "bitirildi" | "bitirdim" | "bitti" | "クリア" | "クリア済み" => "beaten",
        "completed"
        | "completado"
        | "completo"
        | "complete"
        | "acheve"
        | "abgeschlossen"
        | "komplett"
        | "vervollstandigt"
        | "completato"
        | "zakonczone"
        | "ukonczone w 100"
        | "завершено"
        | "проидено на 100"
        | "проидена на 100"
        | "已完成"
        | "全成就"
        | "完美通关"
        | "完美通關"
        | "tamamlandi"
        | "コンプリート"
        | "完全クリア" => "completed",
        "abandoned" | "dropped" | "abandonado" | "abandonne" | "abgebrochen" | "aufgegeben" | "abbandonato" | "porzucone" | "покинуто"
        | "брошено" | "заброшено" | "заброшена" | "已放弃" | "已放棄" | "放弃" | "放棄" | "弃坑" | "棄坑" | "birakildi"
        | "yarim birakildi" | "terk edildi" | "断念" | "投げ出した" => "abandoned",
        "not played"
        | "unplayed"
        | "nao jogado"
        | "no jugado"
        | "sin jugar"
        | "non joue"
        | "pas joue"
        | "nicht gespielt"
        | "ungespielt"
        | "non giocato"
        | "nie grano"
        | "niegrane"
        | "не зіграно"
        | "не играл"
        | "не запускалась"
        | "не сыграно"
        | "未玩"
        | "未玩过"
        | "未玩過"
        | "未游玩"
        | "未遊玩"
        | "oynanmadi"
        | "oynanmamis"
        | "hic oynanmadi"
        | "未プレイ" => "not-played",
        _ => "custom",
    }
}

/// `getCompletionStatuses` ordering: `sortOrder`, then name (`localeCompare`).
pub fn sort_statuses(statuses: &mut [CompletionStatus]) {
    statuses.sort_by(|a, b| {
        a.sort_order.get().partial_cmp(&b.sort_order.get()).unwrap_or(Ordering::Equal).then_with(|| locale_cmp(&a.name, &b.name))
    });
}

/// The statuses in display order. An empty file yields the defaults
/// (Heronite writes them on first read; this does not touch the disk).
pub fn load_statuses(paths: &DataPaths) -> Result<Vec<CompletionStatus>> {
    let file: StatusesFile = json_store::read(&paths.statuses())?;
    Ok(sorted_or_default(file.statuses))
}

pub(crate) fn sorted_or_default(mut statuses: Vec<CompletionStatus>) -> Vec<CompletionStatus> {
    if statuses.is_empty() {
        statuses = default_statuses();
    }
    sort_statuses(&mut statuses);
    statuses
}

/// `slugForMeta` of `Collection/index.tsx`: the id used for grouping.
pub fn resolve_status_id(stored: Option<&str>, statuses: &[CompletionStatus]) -> String {
    if let Some(id) = stored.filter(|s| !s.is_empty()) {
        return id.to_owned();
    }
    statuses
        .iter()
        .find(|s| s.slug == "not-played")
        .or_else(|| statuses.first())
        .map(|s| s.id.clone())
        .unwrap_or_else(|| "not-played".into())
}

/// The status shown by the Focus panel / card dot: `completionStatusId` (or
/// `not-played`) looked up by id; the Focus falls back to the first
/// `not-played` slug, the card to the one with id `not-played`.
pub fn display_status<'a>(stored: Option<&str>, statuses: &'a [CompletionStatus]) -> Option<&'a CompletionStatus> {
    let id = stored.filter(|s| !s.is_empty()).unwrap_or("not-played");
    statuses.iter().find(|s| s.id == id).or_else(|| statuses.iter().find(|s| s.slug == "not-played"))
}

pub fn fallback_status_id(preferred_slug: &str, statuses: &[CompletionStatus]) -> String {
    statuses
        .iter()
        .find(|s| s.slug == preferred_slug)
        .or_else(|| statuses.iter().find(|s| s.id == preferred_slug))
        .or_else(|| statuses.first())
        .map(|s| s.id.clone())
        .unwrap_or_else(|| preferred_slug.to_owned())
}

/// `inferredStatusId`: played if there is playtime, not-played otherwise.
pub fn inferred_status_id(playtime_minutes: f64, statuses: &[CompletionStatus]) -> String {
    fallback_status_id(if playtime_minutes > 0.0 { "played" } else { "not-played" }, statuses)
}

fn maps_playnite(status: &CompletionStatus, playnite_id: &str) -> bool {
    status.playnite_id.as_deref() == Some(playnite_id)
        || status.playnite_ids.as_ref().is_some_and(|ids| ids.iter().any(|i| i == playnite_id))
}

pub fn status_id_for_playnite(playnite_status_id: Option<&str>, statuses: &[CompletionStatus]) -> String {
    if let Some(pid) = playnite_status_id.filter(|s| !s.is_empty()) {
        if let Some(m) = statuses.iter().find(|s| maps_playnite(s, pid)) {
            return m.id.clone();
        }
    }
    fallback_status_id("not-played", statuses)
}

/// `resolvePlayniteStatusId`: `incoming` are the Playnite statuses
/// `(id, name)` of the library being imported.
pub fn resolve_playnite_status_id(
    playnite_status_id: Option<&str>,
    incoming: &[(String, String)],
    statuses: &[CompletionStatus],
) -> String {
    let Some(pid) = playnite_status_id.filter(|s| !s.is_empty()) else {
        return fallback_status_id("not-played", statuses);
    };
    if let Some(m) = statuses.iter().find(|s| maps_playnite(s, pid)) {
        return m.id.clone();
    }
    if let Some((_, name)) = incoming.iter().find(|(id, _)| id == pid) {
        if let Some(found) = status_for_playnite_name(name, statuses) {
            return found.id.clone();
        }
    }
    fallback_status_id("not-played", statuses)
}

fn v2_2_slug_from_status_name(name: &str) -> &'static str {
    match normalize_with(name, |c| c.is_ascii_alphanumeric()).as_str() {
        "playing" | "jogando" => "playing",
        "plan to play" | "planejo jogar" => "plan-to-play",
        "on hold" | "em espera" | "em pausa" => "on-hold",
        "played" | "jogado" => "played",
        "endless" | "continuous" | "on going" | "ongoing" | "aendless" | "uso continuo" => "endless",
        "beaten" | "zerei" | "zerado" => "beaten",
        "completed" | "completado" => "completed",
        "abandoned" | "abandonado" => "abandoned",
        "not played" | "nao jogado" => "not-played",
        _ => "custom",
    }
}

pub fn v2_2_playnite_status_id(playnite_status_id: Option<&str>, incoming: &[(String, String)], statuses: &[CompletionStatus]) -> String {
    let Some(pid) = playnite_status_id.filter(|s| !s.is_empty()) else {
        return fallback_status_id("not-played", statuses);
    };
    if let Some(m) = statuses.iter().find(|s| maps_playnite(s, pid)) {
        return m.id.clone();
    }
    let slug = incoming.iter().find(|(id, _)| id == pid).map_or("custom", |(_, name)| v2_2_slug_from_status_name(name));
    match statuses.iter().find(|s| slug != "custom" && s.slug == slug) {
        Some(found) => found.id.clone(),
        None => fallback_status_id("not-played", statuses),
    }
}

fn status_for_playnite_name<'a>(name: &str, statuses: &'a [CompletionStatus]) -> Option<&'a CompletionStatus> {
    let slug = slug_from_status_name(name);
    let by_slug = (slug != "custom").then(|| statuses.iter().find(|s| s.slug == slug)).flatten();
    let wanted = normalize_status_name(name);
    by_slug.or_else(|| (!wanted.is_empty()).then(|| statuses.iter().find(|s| normalize_status_name(&s.name) == wanted)).flatten())
}

/// Makes every Playnite status of `incoming` (`(id, name)`, the statuses of
/// the library being imported) one of the list's, so the games keep the
/// status they had in Playnite and later imports find it by its id alone:
pub fn ensure_playnite_statuses(paths: &DataPaths, incoming: &[(String, String)]) -> Result<Vec<CompletionStatus>> {
    json_store::update_if_changed::<StatusesFile, _>(&paths.statuses(), |file| {
        let mut statuses = sorted_or_default(file.statuses.clone());
        let mut changed = false;
        for (pid, name) in incoming {
            let (pid, name) = (pid.trim(), name.trim());
            if pid.is_empty() || statuses.iter().any(|s| maps_playnite(s, pid)) {
                continue;
            }
            if let Some(found) = status_for_playnite_name(name, &statuses).map(|s| s.id.clone()) {
                let status = statuses.iter_mut().find(|s| s.id == found).expect("found above");
                status.playnite_ids.get_or_insert_with(Vec::new).push(pid.to_owned());
                changed = true;
                continue;
            }
            if name.is_empty() {
                continue;
            }
            let mut status = new_custom_status(name, &statuses);
            status.id = unique_status_id(&playnite_status_id(pid), &statuses);
            status.playnite_id = Some(pid.to_owned());
            statuses.push(status);
            changed = true;
        }
        sort_statuses(&mut statuses);
        if changed {
            file.statuses = statuses.clone();
        }
        Ok(statuses)
    })
}

fn playnite_status_id(pid: &str) -> String {
    let clean: String = pid.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect::<String>().to_ascii_lowercase();
    format!("playnite_{clean}")
}

fn unique_status_id(base: &str, statuses: &[CompletionStatus]) -> String {
    let taken = |id: &str| statuses.iter().any(|s| s.id == id);
    if !taken(base) {
        return base.to_owned();
    }
    (2..).map(|n| format!("{base}_{n}")).find(|id| !taken(id)).expect("an unused id")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusMergeDecision {
    Unchanged,
    TakePlaynite,
    Conflict,
}

pub fn decide_status_merge(
    local_status: Option<&str>,
    last_playnite_status: Option<&str>,
    playnite_status: Option<&str>,
    from_playnite: &str,
    statuses: &[CompletionStatus],
) -> (String, StatusMergeDecision) {
    let Some(local) = local_status.filter(|s| !s.is_empty()) else {
        return (from_playnite.to_owned(), StatusMergeDecision::TakePlaynite);
    };
    if playnite_status == last_playnite_status {
        return (local.to_owned(), StatusMergeDecision::Unchanged);
    }
    let last_imported = last_playnite_status.filter(|s| !s.is_empty()).map(|s| status_id_for_playnite(Some(s), statuses));
    if last_imported.as_deref() == Some(local) {
        let decision = if from_playnite == local { StatusMergeDecision::Unchanged } else { StatusMergeDecision::TakePlaynite };
        return (from_playnite.to_owned(), decision);
    }
    let decision = if from_playnite == local { StatusMergeDecision::Unchanged } else { StatusMergeDecision::Conflict };
    (local.to_owned(), decision)
}

/// Extra data for [`set_game_status`] when the game has no overlay entry yet.
#[derive(Debug, Clone, Default)]
pub struct SetStatusExtras {
    /// Runner of the game (`zoom` is stored as `sideload`).
    pub runner: Option<String>,
    pub title: Option<String>,
    pub playnite_id: Option<String>,
}

/// `setGameCompletionStatus`: sets `completionStatusId` on the overlay entry of
/// `app_name`. A game without an entry (an Epic game never imported, say) gets
/// a minimal one, exactly like Heronite: `playniteId = heroic_<appName>`,
/// `source = other`, `launchKind = unavailable`. Returns the stored entry.
pub fn set_game_status(paths: &DataPaths, app_name: &str, status_id: &str, extras: &SetStatusExtras) -> Result<LocalGameMeta> {
    let mut changed = false;
    let meta = json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |file| {
        changed = current_status(file, app_name) != Some(status_id);
        Ok(put_status(file, app_name, status_id, extras))
    })?;
    if changed {
        crate::status_history::record_now(paths, &[(app_name.to_owned(), status_id.to_owned())]);
    }
    Ok(meta)
}

fn current_status<'a>(file: &'a LocalMetaFile, app_name: &str) -> Option<&'a str> {
    file.games.get(app_name).and_then(|g| g.completion_status_id.as_deref())
}

/// [`set_game_status`] for many games in one write: `(app_name, status_id,
/// extras)`, each game its own status (an undo puts back different ones).
pub fn set_games_status(paths: &DataPaths, games: &[(String, String, SetStatusExtras)]) -> Result<()> {
    let changed = put_statuses(paths, games)?;
    crate::status_history::record_now(paths, &changed);
    Ok(())
}

/// [`set_games_status`] for changes made earlier, on another PC (the library
/// sync): `at` (RFC 3339) is when each one was made, so the history keeps the
/// day a game was beaten there.
pub fn set_games_status_made_at(paths: &DataPaths, games: &[(String, String, SetStatusExtras, String)]) -> Result<()> {
    let plain: Vec<(String, String, SetStatusExtras)> = games.iter().map(|(a, s, e, _)| (a.clone(), s.clone(), e.clone())).collect();
    let changed = put_statuses(paths, &plain)?;
    let dated: Vec<(String, String, String)> = changed
        .into_iter()
        .map(|(app_name, status_id)| {
            let at = games.iter().find(|(a, ..)| *a == app_name).map(|(.., at)| at.clone()).unwrap_or_default();
            (app_name, status_id, at)
        })
        .collect();
    crate::status_history::record_dated(paths, &dated)
}

fn put_statuses(paths: &DataPaths, games: &[(String, String, SetStatusExtras)]) -> Result<Vec<(String, String)>> {
    if games.is_empty() {
        return Ok(Vec::new());
    }
    let mut changed = Vec::new();
    json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |file| {
        changed.clear();
        for (app_name, status_id, extras) in games {
            if current_status(file, app_name) != Some(status_id.as_str()) {
                changed.push((app_name.clone(), status_id.clone()));
            }
            put_status(file, app_name, status_id, extras);
        }
        Ok(())
    })?;
    Ok(changed)
}

fn put_status(file: &mut LocalMetaFile, app_name: &str, status_id: &str, extras: &SetStatusExtras) -> LocalGameMeta {
    if let Some(existing) = file.games.get_mut(app_name) {
        existing.completion_status_id = Some(status_id.to_owned());
        return existing.clone();
    }
    let meta = minimal_meta(app_name, status_id, extras);
    file.games.insert(app_name.to_owned(), meta.clone());
    meta
}

fn minimal_meta(app_name: &str, status_id: &str, extras: &SetStatusExtras) -> LocalGameMeta {
    let runner = match extras.runner.as_deref() {
        Some("zoom") | None => "sideload",
        Some(other) => other,
    };
    LocalGameMeta {
        app_name: app_name.to_owned(),
        runner: runner.to_owned(),
        playnite_id: extras.playnite_id.clone().unwrap_or_else(|| format!("heroic_{app_name}")),
        source: source_of_runner(extras.runner.as_deref()).into(),
        launch_kind: "unavailable".into(),
        title: extras.title.clone().unwrap_or_else(|| app_name.to_owned()),
        completion_status_id: Some(status_id.to_owned()),
        ..Default::default()
    }
}

/// A game with play time, as [`promote_played`] takes it.
#[derive(Debug, Clone)]
pub struct PlayedGame {
    /// The key of its overlay entry, timestamps and status history.
    pub app_name: String,
    pub minutes: u64,
    /// What a new overlay entry starts with, when the game has none yet.
    pub extras: SetStatusExtras,
}

fn own_not_played_and_played(statuses: &[CompletionStatus]) -> Option<(String, String)> {
    let own =
        |slug: &str| statuses.iter().find(|s| s.slug == slug).or_else(|| statuses.iter().find(|s| s.id == slug)).map(|s| s.id.clone());
    let (not_played, played) = (own("not-played")?, own("played")?);
    (played != not_played).then_some((not_played, played))
}

fn source_of_runner(runner: Option<&str>) -> &'static str {
    match runner {
        Some("legendary") => "epic",
        Some("gog") => "gog",
        Some("nile") => "amazon",
        Some("itch") => "itch",
        _ => "manual",
    }
}

fn is_store_runner(runner: Option<&str>) -> bool {
    matches!(runner, Some("legendary" | "gog" | "nile" | "itch"))
}

/// Set (`true`) in the overlay entry that [`promote_played`] makes for a game
/// that had none. The entry only holds the status: the automatic metadata
/// fill leaves it alone, as it left the game before, instead of searching the
/// web for every played store game and changing their titles and art.
pub const STATUS_ONLY_KEY: &str = "heroniteStatusOnly";

pub fn promote_played(paths: &DataPaths, games: &[PlayedGame]) -> Result<usize> {
    let statuses = load_statuses(paths).unwrap_or_else(|_| default_statuses());
    let Some((not_played, played)) = own_not_played_and_played(&statuses) else { return Ok(0) };
    let chosen = crate::status_history::load(paths);
    let candidates: Vec<&PlayedGame> =
        games.iter().filter(|g| g.minutes > 0 && chosen.get(&g.app_name).is_none_or(Vec::is_empty)).collect();
    if candidates.is_empty() {
        return Ok(0);
    }
    json_store::update_if_changed::<LocalMetaFile, _>(&paths.local_meta(), |file| {
        let mut promoted = 0;
        for game in candidates {
            match file.games.get_mut(&game.app_name) {
                Some(meta) if meta.completion_status_id.as_deref().is_none_or(|s| s.is_empty() || s == not_played) => {
                    meta.completion_status_id = Some(played.clone());
                    promoted += 1;
                }
                Some(_) => {}
                None if !is_store_runner(game.extras.runner.as_deref()) => {}
                None => {
                    let mut meta = minimal_meta(&game.app_name, &played, &game.extras);
                    meta.extra.insert(STATUS_ONLY_KEY.into(), serde_json::Value::Bool(true));
                    file.games.insert(game.app_name.clone(), meta);
                    promoted += 1;
                }
            }
        }
        Ok(promoted)
    })
}

/// `upsertCompletionStatus`: replaces the status with the same id or appends.
pub fn upsert_status(paths: &DataPaths, mut status: CompletionStatus) -> Result<Vec<CompletionStatus>> {
    status.color = normalize_status_color(status.color.as_deref());
    json_store::update::<StatusesFile, _>(&paths.statuses(), |file| {
        let mut statuses = sorted_or_default(std::mem::take(&mut file.statuses));
        match statuses.iter().position(|s| s.id == status.id) {
            Some(i) => statuses[i] = status,
            None => statuses.push(status),
        }
        file.statuses = statuses;
        Ok(sorted_or_default(file.statuses.clone()))
    })
}

/// Updates only the custom colour of status `id`, preserving concurrent edits
/// to other fields and failing if `id` does not exist.
pub fn set_status_color(paths: &DataPaths, id: &str, color: Option<&str>) -> Result<Vec<CompletionStatus>> {
    let normalized = normalize_status_color(color);
    json_store::update_if_changed::<StatusesFile, _>(&paths.statuses(), |file| {
        let mut statuses = sorted_or_default(file.statuses.clone());
        let Some(target) = statuses.iter_mut().find(|s| s.id == id) else {
            anyhow::bail!("status `{id}` no longer exists");
        };
        if target.color != normalized {
            target.color = normalized;
            file.statuses = statuses.clone();
        }
        Ok(statuses)
    })
}

/// A user-created status (slug `custom`) placed after the existing ones.
pub fn new_custom_status(name: &str, statuses: &[CompletionStatus]) -> CompletionStatus {
    let max = statuses.iter().map(|s| s.sort_order.get()).fold(0.0, f64::max);
    let id =
        format!("custom_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or_default());
    CompletionStatus {
        id,
        name: name.trim().to_owned(),
        slug: "custom".into(),
        sort_order: JsNum(max + 10.0),
        color: None,
        playnite_id: None,
        playnite_ids: None,
        extra: Default::default(),
    }
}

/// The status the games of `id` move to when it is deleted: "not-played", or
/// the first other one. `None` when there is no other.
pub fn delete_fallback<'a>(statuses: &'a [CompletionStatus], id: &str) -> Option<&'a CompletionStatus> {
    statuses.iter().find(|s| s.id != id && s.slug == "not-played").or_else(|| statuses.iter().find(|s| s.id != id))
}

/// `deleteCompletionStatus`: the last status cannot be deleted; games using
/// the deleted one move to "not-played" (or the first other status), and so
/// do the Playnite statuses linked to it.
pub fn delete_status(paths: &DataPaths, id: &str) -> Result<Vec<CompletionStatus>> {
    enum Outcome {
        Unchanged(Vec<CompletionStatus>),
        Deleted { statuses: Vec<CompletionStatus>, fallback: String },
    }
    let outcome = json_store::update::<StatusesFile, _>(&paths.statuses(), |file| {
        let statuses = sorted_or_default(std::mem::take(&mut file.statuses));
        if statuses.len() <= 1 {
            file.statuses = statuses.clone();
            return Ok(Outcome::Unchanged(statuses));
        }
        let fallback = delete_fallback(&statuses, id).map(|s| s.id.clone());
        let Some(fallback) = fallback else {
            file.statuses = statuses.clone();
            return Ok(Outcome::Unchanged(statuses));
        };
        let (gone, mut remaining): (Vec<_>, Vec<_>) = statuses.into_iter().partition(|s| s.id == id);
        // Its Playnite statuses go with its games: the next import finds them
        // linked and neither adds it again nor moves its games back.
        let target = remaining.iter_mut().find(|s| s.id == fallback).expect("the fallback is another status");
        for pid in gone.iter().flat_map(|s| s.playnite_id.iter().chain(s.playnite_ids.iter().flatten())) {
            if !pid.is_empty() && !maps_playnite(target, pid) {
                target.playnite_ids.get_or_insert_with(Vec::new).push(pid.clone());
            }
        }
        file.statuses = remaining.clone();
        Ok(Outcome::Deleted { statuses: remaining, fallback })
    })?;
    match outcome {
        Outcome::Unchanged(statuses) => Ok(statuses),
        Outcome::Deleted { statuses, fallback } => {
            json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |file| {
                for meta in file.games.values_mut() {
                    if meta.completion_status_id.as_deref() == Some(id) {
                        meta.completion_status_id = Some(fallback.clone());
                    }
                }
                Ok(())
            })?;
            Ok(sorted_or_default(statuses))
        }
    }
}

/// `reorderCompletionStatuses`: `ids` first (in that order), then the rest in
/// their current order; `sortOrder` renumbered 10, 20, 30...
pub fn reorder_statuses(paths: &DataPaths, ids: &[String]) -> Result<Vec<CompletionStatus>> {
    json_store::update::<StatusesFile, _>(&paths.statuses(), |file| {
        let statuses = sorted_or_default(std::mem::take(&mut file.statuses));
        let mut next: Vec<CompletionStatus> = Vec::with_capacity(statuses.len());
        let mut seen = std::collections::HashSet::new();
        for id in ids {
            let Some(item) = statuses.iter().find(|s| &s.id == id) else { continue };
            if !seen.insert(id.clone()) {
                continue;
            }
            let mut item = item.clone();
            item.sort_order = JsNum(((next.len() + 1) * 10) as f64);
            next.push(item);
        }
        for item in &statuses {
            if seen.contains(&item.id) {
                continue;
            }
            let mut item = item.clone();
            item.sort_order = JsNum(((next.len() + 1) * 10) as f64);
            next.push(item);
        }
        file.statuses = next;
        Ok(sorted_or_default(file.statuses.clone()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn ids(s: &[CompletionStatus]) -> Vec<&str> {
        s.iter().map(|s| s.id.as_str()).collect()
    }

    #[test]
    fn translated_playnite_names_resolve_to_slugs() {
        for (name, slug) in [
            ("Jugando", "playing"),
            ("No jugado", "not-played"),
            ("Completado", "completed"),
            ("En espera", "on-hold"),
            ("Non joué", "not-played"),
            ("Terminé", "beaten"),
            ("Abandonné", "abandoned"),
            ("Nicht gespielt", "not-played"),
            ("Durchgespielt", "beaten"),
            ("Abgebrochen", "abandoned"),
            ("Non giocato", "not-played"),
            ("Completato", "completed"),
            ("Da giocare", "plan-to-play"),
            ("Ukończone", "beaten"),
            ("Porzucone", "abandoned"),
            ("Не играл", "not-played"),
            ("Пройдено", "beaten"),
            ("Играю", "playing"),
            ("Отложено", "on-hold"),
            ("4. Пройдено на 100%", "completed"),
            ("PLAN TO PLAY", "plan-to-play"),
            ("2. Playing", "playing"),
            ("3. On Going", "endless"),
            ("Não Jogado", "not-played"),
            ("1) Zerei", "beaten"),
            ("已通关", "beaten"),
            ("Oynanıyor", "playing"),
            ("Sürekli", "endless"),
            ("クリア済み", "beaten"),
            ("2. プレイ済み", "played"),
        ] {
            assert_eq!(slug_from_status_name(name), slug, "{name}");
        }
        assert_eq!(slug_from_status_name("Wishlist"), "custom");
        assert_eq!(slug_from_status_name("Избранное"), "custom");
        assert_eq!(normalize_status_name("フ\u{309a}レイ中"), normalize_status_name("プレイ中"));
    }

    #[test]
    fn playnite_statuses_are_linked_or_added_once() {
        let (_d, paths) = temp_paths();
        let incoming: Vec<(String, String)> = [
            ("A1", "Beaten"),
            ("A2", "Jugando"),
            ("A3", "Wishlist"),
            ("A4", "Replay Later"),
            ("A5", "replay later"),
            ("", "Nameless id"),
            ("A6", " "),
        ]
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
        let list = ensure_playnite_statuses(&paths, &incoming).unwrap();
        let by = |id: &str| list.iter().find(|s| s.id == id).unwrap();
        assert_eq!(by("beaten").playnite_ids.as_deref(), Some(&["A1".to_string()][..]));
        assert_eq!(by("playing").playnite_ids.as_deref(), Some(&["A2".to_string()][..]));
        let wish = by("playnite_a3");
        assert_eq!((wish.name.as_str(), wish.slug.as_str(), wish.playnite_id.as_deref()), ("Wishlist", "custom", Some("A3")));
        assert_eq!(by("playnite_a4").playnite_ids.as_deref(), Some(&["A5".to_string()][..]));
        assert_eq!(list.len(), 11, "nine defaults and two added");
        assert!(list.windows(2).all(|w| w[0].sort_order.get() <= w[1].sort_order.get()));
        assert_eq!(list.last().unwrap().id, "playnite_a4", "added after the others");
        assert_eq!(load_statuses(&paths).unwrap().len(), 11, "written");

        for (pid, id) in [("A1", "beaten"), ("A2", "playing"), ("A3", "playnite_a3"), ("A5", "playnite_a4")] {
            assert_eq!(resolve_playnite_status_id(Some(pid), &[], &list), id, "{pid}");
        }

        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(86_400);
        fs::File::options().write(true).open(paths.statuses()).unwrap().set_modified(old).unwrap();
        let again = ensure_playnite_statuses(&paths, &incoming).unwrap();
        assert_eq!(ids(&again), ids(&list));
        assert_eq!(json_store::mtime(&paths.statuses()), Some(old));
    }

    fn temp_paths() -> (tempfile::TempDir, DataPaths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        fs::create_dir_all(paths.local_library()).unwrap();
        (dir, paths)
    }

    fn played(app: &str, minutes: u64) -> PlayedGame {
        PlayedGame { app_name: app.into(), minutes, extras: SetStatusExtras { runner: Some("legendary".into()), ..Default::default() } }
    }

    fn stored_status(paths: &DataPaths, app: &str) -> Option<String> {
        let file: LocalMetaFile = json_store::read(&paths.local_meta()).unwrap();
        file.games.get(app)?.completion_status_id.clone()
    }

    #[test]
    fn play_time_moves_the_automatic_status_to_played() {
        let (_d, paths) = temp_paths();
        json_store::write(
            &paths.local_meta(),
            &serde_json::from_value::<LocalMetaFile>(json!({"games": {
                "a": {"appName": "a", "runner": "sideload", "completionStatusId": "not-played", "zz": 1},
                "b": {"appName": "b", "runner": "sideload"},
                "c": {"appName": "c", "runner": "sideload", "completionStatusId": ""},
                "d": {"appName": "d", "runner": "sideload", "completionStatusId": "not-played"},
                "e": {"appName": "e", "runner": "sideload", "completionStatusId": "beaten"},
            }}))
            .unwrap(),
        )
        .unwrap();
        let games = [played("a", 90), played("b", 1), played("c", 5), played("d", 0), played("e", 600)];
        assert_eq!(promote_played(&paths, &games).unwrap(), 3);
        for app in ["a", "b", "c"] {
            assert_eq!(stored_status(&paths, app).as_deref(), Some("played"), "{app}");
        }
        assert_eq!(stored_status(&paths, "d").as_deref(), Some("not-played"), "no play time");
        assert_eq!(stored_status(&paths, "e").as_deref(), Some("beaten"), "another status stays");
        assert_eq!(json_store::read_value(&paths.local_meta()).unwrap()["games"]["a"]["zz"], 1);
        assert!(crate::status_history::load(&paths).is_empty(), "an inferred status is not a choice");
    }

    #[test]
    fn the_source_of_a_new_entry_follows_the_runner_whoever_makes_it() {
        let (_d, paths) = temp_paths();
        for (app, runner, source) in
            [("e", "legendary", "epic"), ("g", "gog", "gog"), ("n", "nile", "amazon"), ("s", "sideload", "manual"), ("z", "zoom", "manual")]
        {
            let extras = SetStatusExtras { runner: Some(runner.into()), ..Default::default() };
            set_game_status(&paths, &format!("set_{app}"), "beaten", &extras).unwrap();
            promote_played(&paths, &[PlayedGame { app_name: format!("promoted_{app}"), minutes: 5, extras }]).unwrap();
            let v = json_store::read_value(&paths.local_meta()).unwrap();
            assert_eq!(v["games"][format!("set_{app}")]["source"], source, "{runner}");
            match is_store_runner(Some(runner)) {
                true => assert_eq!(v["games"][format!("promoted_{app}")]["source"], source, "{runner}"),
                false => assert!(v["games"].get(format!("promoted_{app}")).is_none(), "{runner}: no entry is made"),
            }
        }
        set_game_status(&paths, "none", "beaten", &SetStatusExtras::default()).unwrap();
        assert_eq!(json_store::read_value(&paths.local_meta()).unwrap()["games"]["none"]["source"], "manual");
    }

    #[test]
    fn a_status_the_user_chose_is_never_promoted() {
        let (_d, paths) = temp_paths();
        set_game_status(&paths, "a", "played", &SetStatusExtras::default()).unwrap();
        set_game_status(&paths, "a", "not-played", &SetStatusExtras::default()).unwrap();
        assert_eq!(promote_played(&paths, &[played("a", 600)]).unwrap(), 0);
        assert_eq!(stored_status(&paths, "a").as_deref(), Some("not-played"));
    }

    #[test]
    fn nothing_is_promoted_without_the_lists_own_statuses() {
        for (first, second) in [("beaten", "played"), ("played", "beaten"), ("beaten", "not-played")] {
            let (_d, paths) = temp_paths();
            let list = json!({"statuses": [
                {"id": first, "name": first, "slug": first, "sortOrder": 10},
                {"id": second, "name": second, "slug": second, "sortOrder": 20},
            ]});
            fs::write(paths.statuses(), list.to_string()).unwrap();
            assert_eq!(promote_played(&paths, &[played("a", 90)]).unwrap(), 0, "{first}, {second}");
            assert!(!paths.local_meta().exists(), "{first}, {second}");
        }
    }

    #[test]
    fn custom_status_colors_roundtrip_normalize_and_survive_edits() {
        let (_d, paths) = temp_paths();
        let mut playing = default_statuses().into_iter().find(|s| s.id == "playing").unwrap();
        assert_eq!(status_color_of(&playing).as_deref(), Some("#3ecf8e"));
        assert_eq!(custom_status_color(&playing), None);

        playing.color = Some("  #D55181 ".into());
        let saved = upsert_status(&paths, playing).unwrap();
        let p = saved.iter().find(|s| s.id == "playing").unwrap();
        assert_eq!(p.color.as_deref(), Some("#d55181"));
        assert_eq!(status_color_of(p).as_deref(), Some("#d55181"));

        // Reordering keeps custom colours intact.
        let ids_reordered = vec!["playing".to_string(), "beaten".to_string()];
        let reordered = reorder_statuses(&paths, &ids_reordered).unwrap();
        assert_eq!(reordered[0].id, "playing");
        assert_eq!(reordered[0].color.as_deref(), Some("#d55181"));

        // Deleting another status preserves custom colours.
        let after_del = delete_status(&paths, "abandoned").unwrap();
        assert_eq!(after_del.iter().find(|s| s.id == "playing").unwrap().color.as_deref(), Some("#d55181"));

        // Invalid colour is cleared on upsert and falls back to the slug colour.
        let mut invalid = after_del.iter().find(|s| s.id == "playing").unwrap().clone();
        invalid.color = Some("not-a-hex".into());
        let cleared = upsert_status(&paths, invalid).unwrap();
        let p = cleared.iter().find(|s| s.id == "playing").unwrap();
        assert_eq!(p.color, None);
        assert_eq!(status_color_of(p).as_deref(), Some("#3ecf8e"));
        let raw = json_store::read_value(&paths.statuses()).unwrap();
        let entry = raw["statuses"].as_array().unwrap().iter().find(|s| s["id"] == "playing").unwrap();
        assert!(entry.get("color").is_none(), "default colour is omitted from statuses.json");

        // Legacy or British spelling `colour` is accepted on load.
        let british = json!({"statuses": [
            {"id": "playing", "name": "Playing", "slug": "playing", "sortOrder": 10, "colour": "#199E70"}
        ]});
        fs::write(paths.statuses(), british.to_string()).unwrap();
        let loaded = load_statuses(&paths).unwrap();
        assert_eq!(custom_status_color(&loaded[0]).as_deref(), Some("#199e70"));
        assert_eq!(status_color_of(&loaded[0]).as_deref(), Some("#199e70"));
    }

    #[test]
    fn set_status_color_updates_atomically_and_handles_missing_ids() {
        let (_d, paths) = temp_paths();
        // Seed defaults with a Playnite mapping and custom name on disk.
        let mut seeded = default_statuses();
        let playing = seeded.iter_mut().find(|s| s.id == "playing").unwrap();
        playing.name = "In Progress".into();
        playing.playnite_ids = Some(vec!["pn-1".into()]);
        upsert_status(&paths, playing.clone()).unwrap();

        // Atomic colour edit preserves concurrent name and Playnite mappings.
        let updated = set_status_color(&paths, "playing", Some("#AA11BB")).unwrap();
        let p = updated.iter().find(|s| s.id == "playing").unwrap();
        assert_eq!(p.name, "In Progress");
        assert_eq!(p.playnite_ids.as_deref(), Some(&["pn-1".to_string()][..]));
        assert_eq!(p.color.as_deref(), Some("#aa11bb"));

        // No-op colour write leaves file mtime untouched.
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(86_400);
        fs::File::options().write(true).open(paths.statuses()).unwrap().set_modified(old).unwrap();
        set_status_color(&paths, "playing", Some("#aa11bb")).unwrap();
        assert_eq!(json_store::mtime(&paths.statuses()), Some(old));

        // Resetting to default clears `color` and omits it on disk.
        let reset = set_status_color(&paths, "playing", None).unwrap();
        assert_eq!(reset.iter().find(|s| s.id == "playing").unwrap().color, None);

        // Deleted / unknown id fails instead of recreating the status.
        assert!(set_status_color(&paths, "deleted_status", Some("#3987e5")).is_err());
        assert!(!load_statuses(&paths).unwrap().iter().any(|s| s.id == "deleted_status"));
    }

    #[test]
    fn malformed_and_dual_spelling_status_colors_load_leniently() {
        let (_d, paths) = temp_paths();
        let raw = json!({"statuses": [
            {"id": "a", "name": "NumColor", "slug": "playing", "sortOrder": 10, "color": 123},
            {"id": "b", "name": "ArrColor", "slug": "beaten", "sortOrder": 20, "color": ["#fff"]},
            {"id": "c", "name": "BothValid", "slug": "custom", "sortOrder": 30, "color": "#112233", "colour": "#445566"},
            {"id": "d", "name": "FallbackColour", "slug": "custom", "sortOrder": 40, "color": "invalid", "colour": "#778899"},
            {"id": "e", "name": "PlusSign", "slug": "custom", "sortOrder": 50, "color": "#+12345"}
        ]});
        fs::write(paths.statuses(), raw.to_string()).unwrap();
        let loaded = load_statuses(&paths).unwrap();
        assert_eq!(loaded.len(), 5);
        assert_eq!(status_color_of(&loaded[0]).as_deref(), Some("#3ecf8e"));
        assert_eq!(status_color_of(&loaded[1]).as_deref(), Some("#f4d35e"));
        assert_eq!(status_color_of(&loaded[2]).as_deref(), Some("#112233"));
        assert_eq!(status_color_of(&loaded[3]).as_deref(), Some("#778899"));
        assert_eq!(custom_status_color(&loaded[4]), None);
        assert_eq!(status_color_of(&loaded[4]).as_deref(), Some(FALLBACK_STATUS_COLOR));
    }
}
