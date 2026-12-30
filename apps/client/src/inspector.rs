//! Shows for each field of a material which mod has set it, and who else wanted something else.

use egui::{Align2, Color32, RichText, ScrollArea, Window};
use hs_mod::{Content, Field, Origin, Reason, Setting};
use hs_world::material::MaterialId;

/// There can be as many fields as mods want, but nobody reads this much.
const MAX_LINES: usize = 300;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    /// The field and the value that counts.
    Value(String, String),
    /// Something about the value above, or about the material if there is none yet.
    About(String),
}

/// Everything that is shown about a material.
pub fn lines(content: &Content, material: MaterialId) -> Vec<Line> {
    let merged = content.merged(material).iter().map(|(name, origin)| {
        let place = place(content, origin);
        Line::About(format!("`{name}` is the same, because of {place}"))
    });
    let missing = content.is_missing(material);
    let missing = missing.then(|| Line::About("no mod defines it any more".to_owned()));
    let fields = content.fields(material);
    let mut lines: Vec<_> = (missing
        .into_iter()
        .chain(merged)
        .chain(fields.flat_map(|field| about(content, field))))
    .take(MAX_LINES + 1)
    .collect();
    if lines.len() > MAX_LINES {
        lines[MAX_LINES] = Line::About("and more".to_owned());
    }
    lines
}

fn about<'a>(content: &'a Content, field: Field<'a>) -> impl Iterator<Item = Line> {
    let counts = field
        .setting()
        .expect("fields without a value are left out");
    let value = Line::Value(field.name.to_owned(), counts.value.to_string());
    let from = match &counts.origin {
        None => "a default of the engine".to_owned(),
        Some(origin) if field.settings.is_empty() => {
            format!("a default from {}", place(content, origin))
        }
        Some(origin) => match &counts.about {
            None => format!("from {}", place(content, origin)),
            Some(name) => format!("from {}, about `{name}`", place(content, origin)),
        },
    };
    // The last one of them counts, and has overridden all others.
    let others = field.settings.iter().rev().skip(1);
    let others = others.map(|other| Line::About(overridden(content, counts, other)));
    [value, Line::About(from)].into_iter().chain(others)
}

fn overridden(content: &Content, counts: &Setting, other: &Setting) -> String {
    let [winner, origin] = [counts, other].map(|setting| {
        let origin = setting.origin.as_ref();
        origin.expect("the engine only sets what no mod can change")
    });
    let lost = format!("instead of {} from {}", other.value, place(content, origin));
    if let Some(name) = other.about.as_ref().filter(|_| other.about != counts.about) {
        return format!("{lost}, because that was about `{name}`");
    }
    let mods = content.mods();
    let [later, earlier] = [winner.by, origin.by].map(|by| &mods[by].id);
    let why = match content.reason(winner.by, origin.by) {
        Reason::Uses(between) => {
            let mut chain: Vec<_> = between.iter().map(|id| format!("`{id}`")).collect();
            chain.push(format!("`{earlier}`"));
            format!("because it uses {}", chain.join(", which uses "))
        }
        Reason::Waits(other) => format!("because it uses `{other}`, which loads even later"),
        Reason::Id => "because of the order of their IDs".to_owned(),
    };
    format!("{lost}. `{later}` loads after `{earlier}`, {why}")
}

fn place(content: &Content, origin: &Origin) -> String {
    format!("`{}`, {origin}", content.mods()[origin.by].id)
}

pub fn show(ui: &mut egui::Ui, content: &Content, material: MaterialId) {
    Window::new(content.name(material).as_str())
        .id(egui::Id::unique("inspector"))
        .anchor(Align2::RIGHT_TOP, [-8.0, 8.0])
        .default_width(420.0)
        .resizable(false)
        .collapsible(false)
        .show(ui.ctx(), |ui| {
            ScrollArea::vertical().show(ui, |ui| {
                for line in lines(content, material) {
                    match line {
                        Line::Value(field, value) => {
                            ui.add_space(4.0);
                            let text = RichText::new(format!("{field} = {value}"));
                            ui.label(text.monospace().color(Color32::WHITE));
                        }
                        Line::About(text) => _ = ui.label(text),
                    }
                }
            });
        });
}
