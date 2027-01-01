//! The launcher's texts, one file a language in `texts\` (`key = text` a line), embedded:
//! English and Portuguese (Brazil) complete, the others falling back to English for a key they lack.

/// The launcher's languages: those of the game's own menu (F10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    En,
    Pt,
    Es,
    Fr,
    De,
    It,
    Pl,
    Ru,
    Tr,
    ZhCn,
    ZhTw,
}

impl Lang {
    pub const ALL: [Lang; 11] = [Lang::En, Lang::Pt, Lang::Es, Lang::Fr, Lang::De, Lang::It, Lang::Pl, Lang::Ru, Lang::Tr, Lang::ZhCn, Lang::ZhTw];

    /// The code kept in `launcher.ini` (`ui_language`) and the file's name in `texts\`.
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Pt => "pt",
            Lang::Es => "es",
            Lang::Fr => "fr",
            Lang::De => "de",
            Lang::It => "it",
            Lang::Pl => "pl",
            Lang::Ru => "ru",
            Lang::Tr => "tr",
            Lang::ZhCn => "zh-CN",
            Lang::ZhTw => "zh-TW",
        }
    }

    /// The language's own name, for the picker.
    pub fn name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Pt => "Português",
            Lang::Es => "Español",
            Lang::Fr => "Français",
            Lang::De => "Deutsch",
            Lang::It => "Italiano",
            Lang::Pl => "Polski",
            Lang::Ru => "Русский",
            Lang::Tr => "Türkçe",
            Lang::ZhCn => "简体中文",
            Lang::ZhTw => "繁體中文",
        }
    }

    /// The language of a code (`pt`, `pt-BR`, `zh-TW`, any case), or `None`.
    pub fn from_code(code: &str) -> Option<Lang> {
        let c = code.trim().to_ascii_lowercase();
        if c == "zh-tw" || c == "zh-hk" || c == "zh-hant" {
            return Some(Lang::ZhTw);
        }
        if c == "zh-cn" || c == "zh" || c == "zh-hans" {
            return Some(Lang::ZhCn);
        }
        let primary = c.split('-').next().unwrap_or("");
        Lang::ALL.into_iter().find(|l| l.code() == primary)
    }

    /// The language of Windows' display language (a LANGID), English where there is none.
    pub fn from_windows(id: u16) -> Lang {
        match id & 0x3ff {
            0x16 => Lang::Pt,
            0x0a => Lang::Es,
            0x0c => Lang::Fr,
            0x07 => Lang::De,
            0x10 => Lang::It,
            0x15 => Lang::Pl,
            0x19 => Lang::Ru,
            0x1f => Lang::Tr,
            // Chinese: Simplified in the PRC and Singapore, Traditional elsewhere.
            0x04 => match id >> 10 {
                0x02 | 0x04 => Lang::ZhCn,
                _ => Lang::ZhTw,
            },
            _ => Lang::En,
        }
    }

    /// The decimal mark: a comma in every language here but English and Chinese.
    pub fn decimal_comma(self) -> bool {
        !matches!(self, Lang::En | Lang::ZhCn | Lang::ZhTw)
    }

    /// What groups thousands (`12,288`, `12.288`, `12 288`).
    pub fn thousands(self) -> char {
        match self {
            Lang::En | Lang::ZhCn | Lang::ZhTw => ',',
            Lang::Fr | Lang::Pl | Lang::Ru => '\u{a0}',
            _ => '.',
        }
    }
}

/// A language's file, embedded.
fn file(lang: Lang) -> &'static str {
    match lang {
        Lang::En => include_str!("../texts/en.txt"),
        Lang::Pt => include_str!("../texts/pt.txt"),
        Lang::Es => include_str!("../texts/es.txt"),
        Lang::Fr => include_str!("../texts/fr.txt"),
        Lang::De => include_str!("../texts/de.txt"),
        Lang::It => include_str!("../texts/it.txt"),
        Lang::Pl => include_str!("../texts/pl.txt"),
        Lang::Ru => include_str!("../texts/ru.txt"),
        Lang::Tr => include_str!("../texts/tr.txt"),
        Lang::ZhCn => include_str!("../texts/zh-CN.txt"),
        Lang::ZhTw => include_str!("../texts/zh-TW.txt"),
    }
}

/// A file's text with its escapes made: `\n` a new line, `\\` a backslash.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// A language's texts by key (read once, kept for the run).
fn table(lang: Lang) -> &'static std::collections::HashMap<&'static str, &'static str> {
    use std::collections::HashMap;
    use std::sync::OnceLock;
    static TABLES: [OnceLock<HashMap<&'static str, &'static str>>; 11] = [const { OnceLock::new() }; 11];
    let i = Lang::ALL.iter().position(|l| *l == lang).unwrap_or(0);
    TABLES[i].get_or_init(|| {
        file(lang)
            .lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
            .filter_map(|l| l.split_once(" = "))
            .map(|(k, v)| (k.trim(), &*Box::leak(unescape(v).into_boxed_str())))
            .collect()
    })
}

/// The text of `key` in `lang`, else in English; `None` where there is none (a note's longer
/// help, `<note>_more`, is kept only for the notes that have one).
pub fn find(lang: Lang, key: &str) -> Option<&'static str> {
    table(lang).get(key).or_else(|| table(Lang::En).get(key)).copied()
}

/// The text of `key` in `lang`, else in English, else the key itself (so that a missing one shows).
pub fn text(lang: Lang, key: &str) -> &'static str {
    find(lang, key).unwrap_or_else(|| Box::leak(key.to_owned().into_boxed_str()))
}

/// `template` with `{n}` (and `{n:...}`) replaced by `args[n]`, already formatted by the caller.
pub fn fmt(template: &str, args: &[&str]) -> String {
    let mut out = String::with_capacity(template.len() + 32);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push_str(&rest[open..]);
            return out;
        };
        let inner = &after[..close];
        let index = inner.split(':').next().unwrap_or("");
        match index.parse::<usize>().ok().and_then(|i| args.get(i)) {
            Some(arg) => out.push_str(arg),
            None => {
                out.push('{');
                out.push_str(inner);
                out.push('}');
            }
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_has_every_key_and_its_arguments() {
        let en = table(Lang::En);
        let args = |t: &str| {
            let mut v: Vec<String> = t.match_indices('{').filter_map(|(i, _)| t[i + 1..].split('}').next().map(|a| a.split(':').next().unwrap_or("").to_owned())).collect();
            v.sort();
            v
        };
        for lang in Lang::ALL {
            let t = table(lang);
            for (k, v) in t {
                let english = en.get(k).unwrap_or_else(|| panic!("{}: {k} is no English key", lang.code()));
                assert_eq!(args(v), args(english), "{}: {k}'s arguments", lang.code());
            }
            if matches!(lang, Lang::En | Lang::Pt) {
                assert_eq!(t.len(), en.len(), "{}: every key", lang.code());
            }
        }
    }

    #[test]
    fn the_files_are_sorted_and_have_no_key_twice() {
        for lang in Lang::ALL {
            let keys: Vec<&str> = file(lang).lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()).map(|l| l.split(" = ").next().unwrap_or("")).collect();
            assert!(keys.windows(2).all(|w| w[0] < w[1]), "{}: sorted, once each", lang.code());
        }
    }

    /// A note with a tip (`<note>_more`, behind an "i") is a line of its own: the tip is there in
    /// every language, and the note is one line wide (about 90 characters; Chinese is wider).
    #[test]
    fn a_note_with_a_tip_is_a_line() {
        let tips = |lang: Lang| {
            let mut keys: Vec<&str> = table(lang).keys().copied().filter(|k| k.ends_with("_more")).collect();
            keys.sort_unstable();
            keys
        };
        let english = tips(Lang::En);
        assert!(english.len() > 30, "{}", english.len());
        for lang in Lang::ALL {
            assert_eq!(tips(lang), english, "{}: its tips", lang.code());
            let limit = if matches!(lang, Lang::ZhCn | Lang::ZhTw) { 60 } else { 115 };
            for key in &english {
                let note = key.strip_suffix("_more").unwrap_or(key);
                let (line, more) = (table(lang)[note], table(lang)[key]);
                assert!(!more.trim().is_empty() && line.trim() != more.trim(), "{}: {key}", lang.code());
                // A note is a line; under it a second, in sight (a risk, a cost) or the mods' folders,
                // of two lines at most.
                let mut lines = line.lines();
                let first = lines.next().unwrap_or(line);
                assert!(first.chars().count() <= limit, "{}: {note} is {} characters: {first}", lang.code(), first.chars().count());
                for second in lines.filter(|l| !l.starts_with('{')) {
                    assert!(second.chars().count() <= 2 * limit, "{}: {note}'s second line is {} characters: {second}", lang.code(), second.chars().count());
                }
                // And every sentence in them is closed.
                for each in line.lines().filter(|l| !l.starts_with('{')) {
                    let last = each.trim_end().chars().last().unwrap_or('.');
                    assert!(".!?。！？".contains(last), "{}: {note} ends in {last:?}: {each}", lang.code());
                }
            }
            for key in ["os_na", "m_deps_first_detail", "upd_idle", "upd_installed", "upd_checked_now", "upd_checked_min", "upd_checked_hour"] {
                assert!(table(lang).contains_key(key), "{}: {key}", lang.code());
            }
        }
    }

    /// Support's Settings (export and import), the list of the changed options and the reset of the
    /// game's own options are written in every language, not borrowed from English.
    #[test]
    fn the_settings_texts_are_in_every_language() {
        let keys = [
            "b_close", "b_set_export", "b_set_import", "chg_back", "chg_back_named", "chg_go", "chg_go_named", "chg_none", "chg_note", "chg_tip", "chg_title", "chg_values", "grp_settings", "m_reset_game",
            "m_reset_game_done", "m_reset_game_none", "set_export_failed", "set_export_name", "set_exported", "set_exported_no_game", "set_import_ask", "set_import_bad", "set_import_big", "set_import_done",
            "set_import_name", "set_import_read", "set_import_same", "set_not_text", "t_reset_game", "t_reset_game_note", "t_share", "t_share_note", "t_share_note_more",
        ];
        for lang in Lang::ALL {
            for key in keys {
                assert!(table(lang).get(key).is_some_and(|t| !t.trim().is_empty()), "{}: {key}", lang.code());
            }
        }
    }

    /// The search box's words (its count of results too, said to a screen reader) are written in
    /// every language, not borrowed from English.
    #[test]
    fn the_search_texts_are_in_every_language() {
        for lang in Lang::ALL {
            for key in ["search_count", "search_hint", "search_none", "search_open", "search_tip"] {
                assert!(table(lang).get(key).is_some_and(|t| !t.trim().is_empty()), "{}: {key}", lang.code());
            }
            assert!(table(lang)["search_count"].contains("{0}"), "{}: the count", lang.code());
        }
    }

    /// The suggestion's reason for a card under 10 GB and its one line for the game's options put
    /// back to the default, and the warnings of frame generation on one (with the button of the
    /// first) are written in every language, not borrowed from English; the notes are a line that
    /// ends in a stop, and no text gives a number of MB. The memory is in GB in every language, as
    /// the table's other texts have it.
    #[test]
    fn the_small_card_texts_are_in_every_language() {
        for lang in Lang::ALL {
            let limit = if matches!(lang, Lang::ZhCn | Lang::ZhTw) { 60 } else { 115 };
            for key in ["fg_few_gb", "fg_few_gb_low", "fg_few_gb_use", "reco_game_default", "reco_small"] {
                let t = table(lang).get(key).copied().unwrap_or("");
                assert!(!t.trim().is_empty() && !t.contains("MB"), "{}: {key}", lang.code());
                if lang != Lang::En {
                    assert_ne!(t, table(Lang::En)[key], "{}: {key} is English's", lang.code());
                }
            }
            for key in ["fg_few_gb", "fg_few_gb_low", "reco_small"] {
                let note = table(lang)[key];
                assert!(note.chars().count() <= limit, "{}: {key} is {} characters", lang.code(), note.chars().count());
                assert!(".!?。！？".contains(note.trim_end().chars().last().unwrap_or(' ')), "{}: {key} ends in a stop", lang.code());
                assert!(!note.contains('\n'), "{}: {key} is one line", lang.code());
                assert!(!note.contains(" Go") && !note.contains("ГБ"), "{}: {key} says GB", lang.code());
            }
            // The count of options in the dialog's line.
            assert!(table(lang)["reco_game_default"].contains("{0}"), "{}: the count", lang.code());
        }
        // The old warning (8 GB or less, any upscaler) and the preset's own label (its options are one
        // line now) are gone.
        assert!(table(Lang::En).get("fg_small_card").is_none() && table(Lang::En).get("game_preset").is_none());
    }

    /// The preparation of the shaders before PLAY (its question, the footer, Home's line, Support's
    /// switch) is written in every language, not borrowed from English; its note and Home's line are
    /// one line that ends in a stop, and the footer's count keeps its numbers.
    #[test]
    fn the_prepare_texts_are_in_every_language() {
        let keys = [
            "b_play_unprepared", "b_prepare_play", "b_skip", "hero_prepare", "m_prepare_ask", "prep_checking", "prep_eta", "prep_progress", "prep_skip_tip", "prep_stopping", "prepare_auto",
            "prepare_auto_note",
        ];
        for lang in Lang::ALL {
            let limit = if matches!(lang, Lang::ZhCn | Lang::ZhTw) { 60 } else { 115 };
            for key in keys {
                let t = table(lang).get(key).copied().unwrap_or("");
                assert!(!t.trim().is_empty(), "{}: {key}", lang.code());
                if lang != Lang::En && !matches!(key, "prep_eta" | "prep_progress") {
                    assert_ne!(t, table(Lang::En)[key], "{}: {key} is English's", lang.code());
                }
            }
            for key in ["hero_prepare", "prepare_auto_note"] {
                let note = table(lang)[key];
                assert!(note.chars().count() <= limit, "{}: {key} is {} characters", lang.code(), note.chars().count());
                assert!(".!?。！？".contains(note.trim_end().chars().last().unwrap_or(' ')), "{}: {key} ends in a stop", lang.code());
                assert!(!note.contains('\n'), "{}: {key} is one line", lang.code());
            }
            assert!(table(lang)["prep_progress"].contains("{0}") && table(lang)["prep_progress"].contains("{1}"), "{}", lang.code());
            assert!(table(lang)["prep_eta"].contains("{0}"), "{}", lang.code());
        }
    }

    #[test]
    fn the_console_save_texts_are_in_every_language() {
        let keys = [
            "csave", "csave_ask", "csave_autosave", "csave_bringing", "csave_done", "csave_e_backup", "csave_e_bad", "csave_e_full", "csave_e_none", "csave_e_other", "csave_e_read", "csave_e_sealed",
            "csave_e_zip", "csave_folder", "csave_kept", "csave_looking", "csave_note", "csave_note_more", "csave_pick", "csave_skipped", "csave_wait",
        ];
        for lang in Lang::ALL {
            let limit = if matches!(lang, Lang::ZhCn | Lang::ZhTw) { 60 } else { 115 };
            for key in keys {
                let t = table(lang).get(key).copied().unwrap_or("");
                assert!(!t.trim().is_empty(), "{}: {key}", lang.code());
                // "Folder..." is Polish too.
                assert!(lang == Lang::En || key == "csave_folder" || t != table(Lang::En)[key], "{}: {key} is English's", lang.code());
            }
            let note = table(lang)["csave_note"];
            assert!(note.chars().count() <= limit, "{}: csave_note is {} characters", lang.code(), note.chars().count());
        }
    }

    /// The Servers page is written in every language, not borrowed from English.
    #[test]
    fn the_servers_texts_are_in_every_language() {
        let keys = [
            "grp_americasm", "grp_servers", "srv_answer", "srv_app", "srv_app_get", "srv_app_get_tip", "srv_app_here", "srv_app_note", "srv_count", "srv_full", "srv_join", "srv_join_tip", "srv_kept",
            "srv_loading", "srv_need_app", "srv_no_match", "srv_none", "srv_offline", "srv_own", "srv_players", "srv_search", "srv_whitelist", "sub_servers", "tab_servers",
        ];
        for lang in Lang::ALL {
            for key in keys {
                assert!(table(lang).get(key).is_some_and(|t| !t.trim().is_empty()), "{}: {key}", lang.code());
            }
        }
    }

    #[test]
    fn every_backslash_is_an_escape() {
        // A lone backslash is eaten (`logs\prepare.log` showed as `logsprepare.log`): a path's
        // is written `\\`.
        for lang in Lang::ALL {
            for line in file(lang).lines().filter(|l| !l.starts_with('#')) {
                let mut chars = line.chars();
                while let Some(c) = chars.next() {
                    if c == '\\' {
                        let next = chars.next();
                        assert!(matches!(next, Some('n' | '\\')), "{}: a lone backslash in {line:?}", lang.code());
                    }
                }
            }
        }
    }

    #[test]
    fn a_language_is_found_by_its_code_and_windows_ids() {
        assert_eq!(Lang::from_code("pt-BR"), Some(Lang::Pt));
        assert_eq!(Lang::from_code("zh-TW"), Some(Lang::ZhTw));
        assert_eq!(Lang::from_windows(0x0416), Lang::Pt);
        assert_eq!(Lang::from_windows(0x0804), Lang::ZhCn);
        assert_eq!(Lang::from_windows(0x0404), Lang::ZhTw);
        assert_eq!(Lang::from_windows(0x0c04), Lang::ZhTw);
        assert_eq!(Lang::from_windows(0x0419), Lang::Ru);
        assert_eq!(Lang::from_windows(0x0411), Lang::En);
        assert_eq!(unescape(r"a\nb\\c"), "a\nb\\c");
    }

    #[test]
    fn arguments_take_their_places() {
        assert_eq!(fmt("a {0} b {1:N0} c {2}", &["x", "12"]), "a x b 12 c {2}");
        assert_eq!(text(Lang::En, "no_such_key"), "no_such_key");
    }
}
