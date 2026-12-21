//! The options' costs (`clancy_game::cost`) in the language shown: the
//! line under an option's help in the menu, and the `cost` lines of the
//! launcher's catalogue.

use clancy_game::cost::{self, Cost, Level, RESOURCES, Source};

fn t(key: &str) -> &str {
    clancy_core::i18n::text(key)
}

/// The row's short text.
pub(super) fn text(c: &Cost) -> String {
    t(&format!("cost.text.{}", c.text)).to_owned()
}

/// The row's measured number in words, if it has one.
pub(super) fn amount(c: &Cost) -> Option<String> {
    let a = c.amount?;
    let decimal = t("cost.decimal");
    let numbers: Vec<String> = a.numbers.iter().map(|&n| cost::number(n, decimal)).collect();
    let args: Vec<&dyn std::fmt::Display> = numbers.iter().map(|n| n as &dyn std::fmt::Display).collect();
    Some(clancy_core::i18n::format(&format!("cost.amount.{}", a.id), &args))
}

/// The levels above none, as `GPU: high · VRAM: medium`; the words for no
/// cost when every one is none.
pub(super) fn levels(c: &Cost) -> String {
    let parts: Vec<String> = RESOURCES
        .iter()
        .zip(c.levels)
        .filter(|(_, l)| *l != Level::None)
        .map(|(r, l)| format!("{}: {}", r.to_uppercase(), t(&format!("cost.level.{}", l.as_str()))))
        .collect();
    if parts.is_empty() { t("cost.free").to_owned() } else { parts.join(" · ") }
}

/// The menu's line for the row: its title (measured or estimated), a tab,
/// then the levels, the text and the number.
pub(super) fn note(c: &Cost) -> String {
    let title = t(match c.source {
        Source::Measured => "cost.title.measured",
        Source::Estimated => "cost.title.estimated",
    });
    let mut line = format!("{title}\t{}. {}", levels(c), text(c));
    if let Some(a) = amount(c) {
        line.push(' ');
        line.push_str(&a);
    }
    line
}

/// The menu's line for an option at a value as kept (`default` when left
/// at default); none for an option with no row.
pub(super) fn note_for(key: &str, value: Option<&str>) -> Option<String> {
    cost::of(key, value).map(note)
}

/// The row of a settings-file option at `at`, an index as the menu counts its
/// values (0 the default, then its choices): the default's own row, else the
/// row of the value the layer's default is, else the row for any value. The
/// menu and the catalogue's `default` line both take it.
pub(super) fn of_setting(def: &clancy_game::settings::Setting, at: usize) -> Option<&'static Cost> {
    let value = match at.checked_sub(1) {
        Some(i) => def.choices.get(i).map(|c| c.text),
        None => Some(
            cost::of(def.key, Some("default"))
                .filter(|c| c.value == "default")
                .map(|c| c.value)
                .or_else(|| def.target.layer_default().filter(|d| def.choices.iter().any(|c| c.text == *d)))
                .unwrap_or("default"),
        ),
    };
    cost::of(def.key, value)
}

/// One catalogue line: the row `c` given as the line of `key` at `value`.
fn catalogue_line(key: &str, value: &str, c: &Cost, clean: &impl Fn(&str) -> String) -> String {
    let [gpu, vram, cpu, ram] = c.levels.map(Level::as_str);
    format!(
        "cost\t{key}\t{value}\t{gpu}\t{vram}\t{cpu}\t{ram}\t{}\t{}\t{}",
        c.source.as_str(),
        amount(c).map_or_else(|| "-".to_owned(), |a| clean(&a)),
        clean(&text(c)),
    )
}

/// The catalogue's `cost` lines of an option: its row for any value first,
/// then, for a settings-file option (`default` given), the row its default
/// takes (as F10 shows it), then those of its values.
pub(super) fn catalogue_lines(key: &str, default: Option<&Cost>, clean: impl Fn(&str) -> String) -> Vec<String> {
    let mut rows = cost::rows(key);
    let mut lines: Vec<String> = rows.next().map(|c| catalogue_line(key, c.value, c, &clean)).into_iter().collect();
    if let Some(d) = default {
        lines.push(catalogue_line(key, "default", d, &clean));
    }
    lines.extend(rows.filter(|c| c.value != "default").map(|c| catalogue_line(key, c.value, c, &clean)));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_text_level_and_number_has_its_message() {
        for c in cost::COSTS {
            let key = format!("cost.text.{}", c.text);
            assert!(clancy_core::i18n::lookup(&key).is_some(), "{key} missing");
            if let Some(a) = c.amount {
                let key = format!("cost.amount.{}", a.id);
                let message = clancy_core::i18n::lookup(&key).unwrap_or_else(|| panic!("{key} missing"));
                // Each number has its place and no place is left empty.
                for i in 0..a.numbers.len() {
                    assert!(message.contains(&format!("{{{i}}}")), "{key}: no {{{i}}}");
                }
                assert!(!message.contains(&format!("{{{}}}", a.numbers.len())), "{key}: a place with no number");
            }
        }
        for key in [
            "cost.free",
            "cost.decimal",
            "cost.title.measured",
            "cost.title.estimated",
            "cost.level.low",
            "cost.level.medium",
            "cost.level.high",
        ] {
            assert!(clancy_core::i18n::lookup(key).is_some(), "{key} missing");
        }
    }

    /// The catalogue's `cost` lines as (key, value) -> the fields after the value.
    fn catalogue_costs() -> std::collections::HashMap<(String, String), Vec<String>> {
        super::super::catalogue::text()
            .lines()
            .filter(|l| l.starts_with("cost\t"))
            .map(|l| {
                let f: Vec<&str> = l.split('\t').collect();
                ((f[1].to_owned(), f[2].to_owned()), f[3..].iter().map(|s| (*s).to_owned()).collect())
            })
            .collect()
    }

    /// What a reader of the catalogue takes for `key` at `value`: its line, else the `*` line.
    fn as_read<'a>(
        lines: &'a std::collections::HashMap<(String, String), Vec<String>>,
        key: &str,
        value: &str,
    ) -> &'a Vec<String> {
        lines
            .get(&(key.to_owned(), value.to_owned()))
            .or_else(|| lines.get(&(key.to_owned(), "*".to_owned())))
            .unwrap_or_else(|| panic!("{key}: no cost line"))
    }

    /// The fields F10's row shows, as the catalogue writes them.
    fn fields(c: &Cost) -> Vec<String> {
        let clean = |t: &str| t.replace(['\t', '\r', '\n'], " ");
        catalogue_line("k", "v", c, &clean).split('\t').skip(3).map(str::to_owned).collect()
    }

    #[test]
    fn f10_and_the_catalogue_give_the_same_cost_at_every_value_of_every_option() {
        let lines = catalogue_costs();
        let listed = |key: &str| lines.keys().any(|(k, _)| k == key);
        let mut checked = 0;
        for def in clancy_game::settings::SETTINGS.iter().filter(|d| listed(d.key)) {
            for at in 0..=def.choices.len() {
                let value = if at == 0 { "default" } else { def.choices[at - 1].text };
                let menu = of_setting(def, at).unwrap_or_else(|| panic!("{}: no cost", def.key));
                assert_eq!(&fields(menu), as_read(&lines, def.key, value), "{} at {value}", def.key);
                checked += 1;
            }
        }
        for o in super::super::extra::STARTS.iter().filter(|o| listed(o.key)) {
            for &(value, _) in o.values {
                let menu = cost::of(o.key, Some(value)).unwrap_or_else(|| panic!("{}: no cost", o.key));
                assert_eq!(&fields(menu), as_read(&lines, o.key, value), "{} at {value}", o.key);
                checked += 1;
            }
        }
        assert!(checked > 500, "{checked}");
        // The default of an option whose layer default is one of its values reads that value's row.
        let mode = lines.get(&("upscaler_mode".to_owned(), "default".to_owned())).expect("a default line");
        assert_eq!(mode, as_read(&lines, "upscaler_mode", "performance"));
        let fg = lines.get(&("frame_generation".to_owned(), "default".to_owned())).expect("a default line");
        assert_eq!(fg, as_read(&lines, "frame_generation", "off"));
    }

    #[test]
    fn the_note_has_a_title_a_tab_and_the_levels() {
        let hdr = cost::of("hdr", Some("on")).expect("hdr on");
        let line = note(hdr);
        let (title, rest) = line.split_once('\t').expect("a tab");
        assert!(!title.is_empty());
        assert!(rest.starts_with("GPU: "), "{rest}");
        assert!(rest.contains(" · VRAM: "), "{rest}");
        assert!(rest.contains("77"), "{rest}");
        let free = cost::of("language", None).expect("language");
        assert!(!note(free).contains("GPU"), "{}", note(free));
    }
}
