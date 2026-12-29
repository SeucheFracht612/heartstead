//! What players can do.

use std::collections::BTreeMap;

use hs_sim::movement::{Abilities, Ability};

use crate::{
    content::Origin,
    fields::Fields,
    problem::{Problem, Problems, Report},
    resolve::set_twice,
};

/// Everything that stands in `[player]` in the files of all mods. The last mod wins.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Player(BTreeMap<&'static str, (f64, Origin)>);

impl Player {
    /// The tables have to be in the order in which their mods load.
    pub fn read(tables: Vec<(usize, Fields<'_>)>, report: &Report) -> Self {
        let mut values: BTreeMap<&'static str, (f64, Origin)> = BTreeMap::new();
        for (by, mut table) in tables {
            for ability in &Ability::ALL {
                let Some(node) = table.get(ability.name) else {
                    continue;
                };
                let number = node.number().filter(|number| ability.allows(*number));
                let Some(number) = node.expect(&ability.what(), number) else {
                    continue;
                };
                let origin = node.origin(by);
                let last = values.insert(ability.name, (number, origin));
                if let Some((_, last)) = last.filter(|(_, last)| last.by == by) {
                    node.report(set_twice(&last));
                }
            }
            table.finish();
        }
        let player = Self(values);
        if let Ok(Err(bad)) = player.abilities().map(|abilities| abilities.check()) {
            let (_, origin) = &player.0[bad.name];
            report.add(Problem {
                file: origin.file.to_string(),
                line: Some(origin.line),
                field: format!("player.{}", bad.name),
                message: bad.problem.to_owned(),
            });
        }
        player
    }

    /// Fails if something is missing.
    pub fn abilities(&self) -> Result<Abilities, Problems> {
        let all = Ability::ALL.iter().map(|ability| ability.name);
        let missing: Vec<_> = (all.filter(|name| !self.0.contains_key(name)))
            .map(|name| format!("`{name}`"))
            .collect();
        let report = Report::default();
        if !missing.is_empty() {
            let missing = missing.join(", ");
            report.about(
                "all mods",
                format!("nobody says in `[player]` what players can do: {missing} is missing"),
            );
        }
        report.check()?;
        Ok(Abilities::from_fn(|ability| self.0[ability.name].0))
    }
}
