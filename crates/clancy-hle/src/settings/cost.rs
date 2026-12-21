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

/// The catalogue's `cost` lines of an option, its row for any value first.
pub(super) fn catalogue_lines(key: &str, clean: impl Fn(&str) -> String) -> Vec<String> {
    cost::rows(key)
        .map(|c| {
            let [gpu, vram, cpu, ram] = c.levels.map(Level::as_str);
            format!(
                "cost\t{key}\t{}\t{gpu}\t{vram}\t{cpu}\t{ram}\t{}\t{}\t{}",
                c.value,
                c.source.as_str(),
                amount(c).map_or_else(|| "-".to_owned(), |a| clean(&a)),
                clean(&text(c)),
            )
        })
        .collect()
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
