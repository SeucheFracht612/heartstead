//! The program as somebody starts it.

use std::{
    fs::{self, File},
    io::BufReader,
    path::Path,
    process::{self, Command, Output},
};

fn run(words: &[&str]) -> Output {
    let mods = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mods");
    xtask::build_mods(&mods).unwrap();
    let mut program = Command::new(env!("CARGO_BIN_EXE_world_tool"));
    program.args(words).arg("--mods").arg(mods);
    program.output().unwrap()
}

#[test]
fn it_draws_the_sandbox() {
    let folder = std::env::temp_dir().join(format!("heartstead-world-{}", process::id()));
    fs::create_dir_all(&folder).unwrap();
    for (command, [width, height]) in [("map", [96, 64]), ("section", [96, 32])] {
        let file = folder.join(command).with_extension("png");
        let path = file.to_str().unwrap();
        // The middle is 8 m behind the beginning of a chunk along x, and exactly there along z.
        let words = [command, "--at", "8,16,32", "--size", "64", "--out", path];
        let output = run(&words);
        assert!(output.status.success(), "{output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.contains("x from -32 to 64"), "{text}");

        let png = png::Decoder::new(BufReader::new(File::open(&file).unwrap()));
        let mut png = png.read_info().unwrap();
        let mut bytes = vec![0; png.output_buffer_size().unwrap()];
        let info = png.next_frame(&mut bytes).unwrap();
        assert_eq!([info.width, info.height], [width, height], "{command}");
        let (colors, _) = bytes.as_chunks::<3>();
        assert_eq!(colors.len(), (width * height) as usize);
        assert!(!colors.contains(&[255, 0, 255]), "something is missing");
        assert!(colors.iter().any(|color| *color != colors[0]));
    }
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn it_says_what_is_wrong() {
    let output = run(&["map", "--step", "3"]);
    assert!(!output.status.success());
    let text = String::from_utf8(output.stderr).unwrap();
    assert!(text.contains("--step"), "{text}");
}
