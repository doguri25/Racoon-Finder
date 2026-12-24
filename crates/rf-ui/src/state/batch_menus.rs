//! The menus of the window that gives many items new names, drawn by the app ([`super::menu`]): the
//! kinds of rules under 규칙 추가, the variables a template can have, and the kept lists of rules.
//! `controller::batch` carries out what is chosen, by these ids: `kind:N` ([`RuleKind::ALL`]),
//! `variable:N` ([`Variable::ALL`]), `last`, `preset:N`, `keep` and `forget:N`.

use rf_rename::Variable;

use super::menu::MenuItem;
use crate::batch::RuleKind;
use crate::settings::RenameSettings;
use crate::words;

/// The kinds of rules there are to add.
pub fn kinds_menu() -> Vec<MenuItem> {
    let kinds = RuleKind::ALL.iter().enumerate();
    kinds
        .map(|(at, kind)| MenuItem::item(format!("kind:{at}"), words::rule_kind(*kind)))
        .collect()
}

/// The variables, each with the word it is written as.
pub fn variables_menu() -> Vec<MenuItem> {
    let variables = Variable::ALL.iter().enumerate();
    variables
        .map(|(at, variable)| {
            MenuItem::item(format!("variable:{at}"), words::variable(*variable))
                .with_shortcut(format!("{{{}}}", variable.word()))
        })
        .collect()
}

/// The kept lists of rules of `settings`; `can_keep`: the rules of the window can be kept too.
pub fn presets_menu(settings: &RenameSettings, can_keep: bool) -> Vec<MenuItem> {
    let named = |id: &str| -> Vec<MenuItem> {
        let presets = settings.presets.iter().enumerate();
        presets
            .map(|(at, preset)| MenuItem::item(format!("{id}:{at}"), &preset.name))
            .collect()
    };
    let mut items = vec![
        MenuItem::item("last", words::rules_used_last()).enabled_if(!settings.last.is_empty()),
        MenuItem::separator(),
    ];
    if !settings.presets.is_empty() {
        items.extend(named("preset"));
        items.push(MenuItem::separator());
    }
    items.push(MenuItem::item("keep", words::keep_rules()).enabled_if(can_keep));
    if !settings.presets.is_empty() {
        items.push(MenuItem::submenu(words::forget_preset(), named("forget")));
    }
    items
}
