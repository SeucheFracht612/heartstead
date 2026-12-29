//! What can be asked for on the command line.

use std::path::PathBuf;

use hs_core::{pos::VoxelPos, rng::Seed};

pub const HELP: &str = "\
Usage: cargo xtask world <command> [options]

  map            Draw the land from above, with x to the right and z down
  section        Draw a cut through the land along x, half as high as it is wide
  check          Make several hundred chunks in every way that must not matter, and say what is
                 wrong

  --mods FOLDER  Load the mods in FOLDER instead of those in `mods`. Can be used several times
  --seed NUMBER  Look at the world that belongs to this number, instead of number 0

Only for pictures:
  --at X,Y,Z     What is in the middle. Without it, that is where the world begins. A map does not
                 show what is higher than Y with 32 m of free sky below it
  --size METRES  How much there is to see from left to right, instead of 1024 m
  --step METRES  How much one pixel stands for: 1, 2, 4, or another power of two up to 256.
                 Trees and other features are only there with 1, which is the default
  --out FILE     Where to write it, instead of `map.png` or `section.png`";

/// How many pixels a picture can have along each side.
const MAX_PIXELS: i64 = 8192;
const MAX_STEP: i64 = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Map,
    Section,
    Check,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub command: Command,
    /// Each folder in one of these is a mod.
    pub mods: Vec<PathBuf>,
    pub seed: Seed,
    pub at: Option<VoxelPos>,
    pub size: i64,
    pub step: i64,
    pub out: PathBuf,
}

impl Options {
    /// Reads the words after the name of the program. `None` means that somebody wants to see
    /// [`HELP`]. The error is meant for them, too.
    pub fn read(words: impl IntoIterator<Item = String>) -> Result<Option<Self>, String> {
        let mut words = words.into_iter();
        let command = words.next().ok_or(HELP)?;
        let command = match command.as_str() {
            "map" => Command::Map,
            "section" => Command::Section,
            "check" => Command::Check,
            "--help" => return Ok(None),
            _ => return Err(format!("There is no command \"{command}\".\n\n{HELP}")),
        };
        let mut options = Self {
            command,
            mods: vec![],
            seed: Seed(0),
            at: None,
            size: 1024,
            step: 1,
            out: match command {
                Command::Section => "section.png".into(),
                _ => "map.png".into(),
            },
        };
        while let Some(word) = words.next() {
            let word = word.as_str();
            if command == Command::Check && ["--at", "--size", "--step", "--out"].contains(&word) {
                return Err(format!("{word} is only for pictures."));
            }
            match word {
                "--mods" => {
                    let folder = words.next().ok_or("--mods needs the name of a folder.")?;
                    options.mods.push(folder.into());
                }
                "--seed" => {
                    let seed = words.next().and_then(|word| word.parse().ok());
                    let seed =
                        seed.ok_or("--seed needs a number from 0 to 18446744073709551615.")?;
                    options.seed = Seed(seed);
                }
                "--at" => {
                    let at = words.next().and_then(|word| place(&word));
                    options.at = Some(at.ok_or(
                        "--at needs three numbers inside the world with commas, such as 0,50,0.",
                    )?);
                }
                "--size" => {
                    let size = words.next().and_then(|word| word.parse().ok());
                    let size = size.filter(|size| *size > 0);
                    options.size = size.ok_or("--size needs a number of metres.")?;
                }
                "--step" => {
                    let step = words.next().and_then(|word| word.parse::<i64>().ok());
                    let is_possible =
                        |step: &i64| (1..=MAX_STEP).contains(step) && step.count_ones() == 1;
                    options.step = step
                        .filter(is_possible)
                        .ok_or("--step needs 1, 2, 4, or another power of two up to 256.")?;
                }
                "--out" => {
                    let file = words.next().ok_or("--out needs the name of a file.")?;
                    options.out = file.into();
                }
                "--help" => return Ok(None),
                _ => return Err(format!("There is no option \"{word}\".\n\n{HELP}")),
            }
        }
        if options.size > MAX_PIXELS * options.step {
            return Err(format!(
                "A picture can only have {MAX_PIXELS} pixels along each side. For {} m, --step \
                 has to be larger than {}.",
                options.size, options.step
            ));
        }
        if options.mods.is_empty() {
            options.mods.push("mods".into());
        }
        Ok(Some(options))
    }
}

fn place(word: &str) -> Option<VoxelPos> {
    let parts: Option<Vec<i64>> = word.split(',').map(|part| part.parse().ok()).collect();
    let [x, y, z] = parts?.try_into().ok()?;
    VoxelPos::new(x, y, z).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(words: &[&str]) -> Result<Option<Options>, String> {
        Options::read(words.iter().map(|&word| word.to_owned()))
    }

    #[test]
    fn everything_has_a_default() {
        for (word, command, out) in [
            ("map", Command::Map, "map.png"),
            ("section", Command::Section, "section.png"),
        ] {
            let expected = Options {
                command,
                mods: vec!["mods".into()],
                seed: Seed(0),
                at: None,
                size: 1024,
                step: 1,
                out: out.into(),
            };
            assert_eq!(read(&[word]), Ok(Some(expected)));
        }
        let check = read(&["check"]).unwrap().unwrap();
        assert_eq!(check.command, Command::Check);
    }

    #[test]
    fn everything_can_be_set() {
        let expected = Options {
            command: Command::Section,
            mods: vec!["my mods".into(), "more".into()],
            seed: Seed(u64::MAX),
            at: Some(VoxelPos::new(-5, 60, 700).unwrap()),
            size: 100_000,
            step: 256,
            out: "a/b.png".into(),
        };
        let words = [
            "section",
            "--mods",
            "my mods",
            "--seed",
            "18446744073709551615",
            "--at",
            "-5,60,700",
            "--size",
            "100000",
            "--step",
            "256",
            "--out",
            "a/b.png",
            "--mods",
            "more",
        ];
        assert_eq!(read(&words), Ok(Some(expected)));
        for word in words.iter().filter(|word| word.starts_with("--")) {
            assert!(HELP.contains(word), "{word}");
        }
        assert_eq!(read(&["--help"]), Ok(None));
        assert_eq!(read(&["map", "--help"]), Ok(None));
    }

    #[test]
    fn mistakes_are_named() {
        for (words, expected) in [
            (&["fly"][..], "\"fly\""),
            (&[], "Usage"),
            (&["--seed", "1"], "\"--seed\""),
            (&["map", "check"], "\"check\""),
            (&["map", "--large"], "\"--large\""),
            (&["map", "--mods"], "--mods"),
            (&["map", "--out"], "--out"),
            (&["map", "--seed", "-1"], "--seed"),
            (&["map", "--at", "1,2"], "--at"),
            (&["map", "--at", "1,2,3,4"], "--at"),
            (&["map", "--at", "1,b,3"], "--at"),
            (&["map", "--at", "0,0,536870912"], "--at"),
            (&["map", "--step", "3"], "--step"),
            (&["map", "--step", "0"], "--step"),
            (&["map", "--step", "512"], "--step"),
            (&["map", "--size", "0"], "--size"),
            (&["map", "--size", "8193"], "--step"),
            (&["map", "--size", "9223372036854775807"], "--step"),
            // It decides itself where to look.
            (&["check", "--at", "1,2,3"], "--at"),
            (&["check", "--size", "5"], "--size"),
            (&["check", "--step", "2"], "--step"),
            (&["check", "--out", "a"], "--out"),
        ] {
            let message = read(words).unwrap_err();
            assert!(message.contains(expected), "{words:?}: {message}");
        }
        assert!(read(&["map", "--size", "8192"]).is_ok());
        assert!(read(&["map", "--size", "16384", "--step", "2"]).is_ok());
    }
}
