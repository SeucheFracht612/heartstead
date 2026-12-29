//! Which graphics card to use.

use crate::VulkanError;

/// Kinds of graphics cards, best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Kind {
    Dedicated,
    Integrated,
    Virtual,
    /// The processor pretends to be a graphics card.
    Software,
}

#[derive(Debug, Clone)]
pub(crate) struct Candidate {
    pub name: String,
    pub kind: Kind,
    /// The Vulkan version, as major and minor.
    pub version: (u32, u32),
    /// Whether it can draw, and show the result in the window if there is one.
    pub can_draw: bool,
    /// Whether one command can start many draws. Vulkan does not demand this, but every card from
    /// the last ten years can do it.
    pub many_draws: bool,
}

/// The index of the best graphics card, or of the first one whose name contains `wanted`.
pub(crate) fn choose(found: &[Candidate], wanted: Option<&str>) -> Result<usize, VulkanError> {
    let mut usable: Vec<usize> = (0..found.len()).filter(|&i| found[i].usable()).collect();
    let list = || found.iter().map(Candidate::describe).collect();
    if usable.is_empty() {
        return Err(VulkanError::NoUsableGpu { found: list() });
    }
    if let Some(wanted) = wanted {
        let name = wanted.to_lowercase();
        usable.retain(|&i| found[i].name.to_lowercase().contains(&name));
    }
    // Of several equally good ones, this takes the first.
    let best = usable.into_iter().min_by_key(|&i| found[i].kind);
    best.ok_or_else(|| VulkanError::UnknownGpu {
        wanted: wanted.unwrap_or_default().to_owned(),
        found: list(),
    })
}

impl Candidate {
    fn usable(&self) -> bool {
        self.can_draw && self.many_draws && self.version >= (1, 3)
    }

    fn describe(&self) -> String {
        let (major, minor) = self.version;
        if self.version < (1, 3) {
            format!("{} (Vulkan {major}.{minor})", self.name)
        } else if !self.can_draw {
            format!("{} (cannot draw to this window)", self.name)
        } else if !self.many_draws {
            format!("{} (cannot start many draws at once)", self.name)
        } else {
            self.name.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpu(name: &str, kind: Kind, version: (u32, u32)) -> Candidate {
        Candidate {
            name: name.to_owned(),
            kind,
            version,
            can_draw: true,
            many_draws: true,
        }
    }

    #[test]
    fn a_dedicated_card_wins_wherever_it_is_in_the_list() {
        let mut found = vec![
            gpu("Software", Kind::Software, (1, 4)),
            gpu("Integrated", Kind::Integrated, (1, 4)),
            gpu("Dedicated", Kind::Dedicated, (1, 3)),
            gpu("Virtual", Kind::Virtual, (1, 3)),
        ];
        assert_eq!(choose(&found, None).unwrap(), 2);
        found.remove(2);
        assert_eq!(choose(&found, None).unwrap(), 1);
        found.remove(1);
        assert_eq!(choose(&found, None).unwrap(), 1);
        found.remove(1);
        assert_eq!(choose(&found, None).unwrap(), 0);
    }

    #[test]
    fn the_first_of_two_equal_cards_wins() {
        let found = [
            gpu("Software", Kind::Software, (1, 3)),
            gpu("A", Kind::Dedicated, (1, 3)),
            gpu("B", Kind::Dedicated, (1, 4)),
        ];
        assert_eq!(choose(&found, None).unwrap(), 1);
    }

    #[test]
    fn an_old_card_or_one_that_cannot_draw_is_never_used() {
        let mut blind = gpu("Blind", Kind::Dedicated, (1, 4));
        blind.can_draw = false;
        let mut slow = gpu("Slow", Kind::Dedicated, (1, 4));
        slow.many_draws = false;
        let found = [
            gpu("Old", Kind::Dedicated, (1, 2)),
            blind,
            slow,
            gpu("New", Kind::Integrated, (2, 0)),
        ];
        assert_eq!(choose(&found, None).unwrap(), 3);
        let error = choose(&found[..3], None).unwrap_err().to_string();
        assert_eq!(
            error,
            "No graphics card with a driver for Vulkan 1.3 was found. Installing a current driver \
             may help. Found: Old (Vulkan 1.2), Blind (cannot draw to this window), \
             Slow (cannot start many draws at once)."
        );
        let error = choose(&[], None).unwrap_err().to_string();
        assert!(error.ends_with("There is none at all."), "{error}");
    }

    #[test]
    fn a_setting_can_pick_another_card_by_part_of_its_name() {
        let found = [
            gpu("NVIDIA GeForce RTX 4070", Kind::Dedicated, (1, 4)),
            gpu("Intel(R) UHD Graphics", Kind::Integrated, (1, 3)),
            gpu("Intel Ancient", Kind::Integrated, (1, 1)),
        ];
        for wanted in ["uhd", "INTEL"] {
            assert_eq!(choose(&found, Some(wanted)).unwrap(), 1);
        }
        for wanted in ["Radeon", "ancient"] {
            let error = choose(&found, Some(wanted)).unwrap_err().to_string();
            assert!(
                error.contains(wanted) && error.contains("RTX 4070"),
                "{error}"
            );
        }
    }
}
