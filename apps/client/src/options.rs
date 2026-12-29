//! What can be set when starting the client.

use std::{path::PathBuf, time::Duration};

use hs_core::rng::Seed;

pub const HELP: &str = "\
Usage: heartstead [options]

  --mods FOLDER   Load the mods in FOLDER instead of those in `mods`. Can be used several times
  --seed NUMBER   Play in the world that belongs to this number, instead of number 0
  --check         Look for mistakes in the mods and for materials that exist twice, and end
  --gpu NAME      Use the graphics card whose name contains NAME
  --no-vsync      Draw as many frames as possible
  --report        Print measurements once per second
  --validation    Let Vulkan look for mistakes in the renderer (needs the Vulkan SDK)
  --delay MS      Let messages to and from the server take this many milliseconds longer
  --loss PERCENT  Lose this many of them on the way, from 0 to 90
  --help          Show this text";

#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    /// Each folder in one of these is a mod.
    pub mods: Vec<PathBuf>,
    pub seed: Seed,
    pub check: bool,
    pub gpu: Option<String>,
    pub vsync: bool,
    pub report: bool,
    pub validation: bool,
    /// In each direction.
    pub delay: Duration,
    /// From 0 to 0.9.
    pub loss: f32,
    pub help: bool,
}

impl Options {
    /// Reads the words after the name of the program. The error is meant for the player.
    pub fn read(words: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut options = Self {
            mods: vec![],
            seed: Seed(0),
            check: false,
            gpu: None,
            vsync: true,
            report: false,
            validation: false,
            delay: Duration::ZERO,
            loss: 0.0,
            help: false,
        };
        let mut words = words.into_iter();
        while let Some(word) = words.next() {
            match word.as_str() {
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
                "--check" => options.check = true,
                "--gpu" => {
                    let name = words.next();
                    options.gpu = Some(name.ok_or("--gpu needs the name of a graphics card.")?);
                }
                "--no-vsync" => options.vsync = false,
                "--report" => options.report = true,
                "--validation" => options.validation = true,
                "--delay" => {
                    let ms = number(words.next(), 10_000);
                    let ms = ms.ok_or("--delay needs a number from 0 to 10000.")?;
                    options.delay = Duration::from_millis(ms.into());
                }
                "--loss" => {
                    let percent = number(words.next(), 90);
                    let percent = percent.ok_or("--loss needs a number from 0 to 90.")?;
                    options.loss = percent as f32 / 100.0;
                }
                "--help" => options.help = true,
                _ => return Err(format!("There is no option \"{word}\".\n\n{HELP}")),
            }
        }
        if options.mods.is_empty() {
            options.mods.push("mods".into());
        }
        Ok(options)
    }
}

fn number(word: Option<String>, most: u32) -> Option<u32> {
    word?.parse().ok().filter(|n| *n <= most)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(words: &[&str]) -> Result<Options, String> {
        Options::read(words.iter().map(|&word| word.to_owned()))
    }

    #[test]
    fn everything_has_a_default() {
        let expected = Options {
            mods: vec!["mods".into()],
            seed: Seed(0),
            check: false,
            gpu: None,
            vsync: true,
            report: false,
            validation: false,
            delay: Duration::ZERO,
            loss: 0.0,
            help: false,
        };
        assert_eq!(read(&[]), Ok(expected));
    }

    #[test]
    fn everything_can_be_set() {
        let expected = Options {
            mods: vec!["my mods".into(), "more".into()],
            seed: Seed(u64::MAX),
            check: true,
            gpu: Some("Intel Arc".to_owned()),
            vsync: false,
            report: true,
            validation: true,
            delay: Duration::from_millis(100),
            loss: 0.03,
            help: true,
        };
        let words = [
            "--mods",
            "my mods",
            "--report",
            "--seed",
            "18446744073709551615",
            "--check",
            "--gpu",
            "Intel Arc",
            "--no-vsync",
            "--help",
            "--validation",
            "--delay",
            "100",
            "--loss",
            "3",
            "--mods",
            "more",
        ];
        assert_eq!(read(&words), Ok(expected));
        for word in words.iter().filter(|word| word.starts_with("--")) {
            assert!(HELP.contains(word), "{word}");
        }
    }

    #[test]
    fn mistakes_are_named() {
        assert!(read(&["--vsync"]).unwrap_err().contains("--vsync"));
        assert!(read(&["fast"]).unwrap_err().contains("fast"));
        assert!(read(&["--report", "--gpu"]).unwrap_err().contains("--gpu"));
        assert!(read(&["--mods"]).unwrap_err().contains("--mods"));
        for (option, most) in [
            ("--delay", "10000"),
            ("--loss", "90"),
            ("--seed", "18446744073709551615"),
        ] {
            assert!(read(&[option, most]).is_ok());
            for wrong in ["-1", "18446744073709551616", "91000 ", "a", "3.5"] {
                let message = read(&[option, wrong]).unwrap_err();
                assert!(message.contains(option) && message.contains(most));
            }
            assert!(read(&[option]).is_err());
        }
    }
}
