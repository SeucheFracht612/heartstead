//! What can be set when starting the client.

pub const HELP: &str = "\
Usage: heartstead [options]

  --gpu NAME      Use the graphics card whose name contains NAME
  --no-vsync      Draw as many frames as possible
  --report        Print measurements once per second
  --validation    Let Vulkan look for mistakes in the renderer (needs the Vulkan SDK)
  --help          Show this text";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub gpu: Option<String>,
    pub vsync: bool,
    pub report: bool,
    pub validation: bool,
    pub help: bool,
}

impl Options {
    /// Reads the words after the name of the program. The error is meant for the player.
    pub fn read(words: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut options = Self {
            gpu: None,
            vsync: true,
            report: false,
            validation: false,
            help: false,
        };
        let mut words = words.into_iter();
        while let Some(word) = words.next() {
            match word.as_str() {
                "--gpu" => {
                    let name = words.next();
                    options.gpu = Some(name.ok_or("--gpu needs the name of a graphics card.")?);
                }
                "--no-vsync" => options.vsync = false,
                "--report" => options.report = true,
                "--validation" => options.validation = true,
                "--help" => options.help = true,
                _ => return Err(format!("There is no option \"{word}\".\n\n{HELP}")),
            }
        }
        Ok(options)
    }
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
            gpu: None,
            vsync: true,
            report: false,
            validation: false,
            help: false,
        };
        assert_eq!(read(&[]), Ok(expected));
    }

    #[test]
    fn everything_can_be_set() {
        let expected = Options {
            gpu: Some("Intel Arc".to_owned()),
            vsync: false,
            report: true,
            validation: true,
            help: true,
        };
        let words = [
            "--report",
            "--gpu",
            "Intel Arc",
            "--no-vsync",
            "--help",
            "--validation",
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
    }
}
