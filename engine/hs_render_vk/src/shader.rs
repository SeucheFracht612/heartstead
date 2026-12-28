//! Turns shaders from WGSL into SPIR-V, the format that Vulkan reads.

use naga::{
    back::spv,
    front::wgsl,
    valid::{Capabilities, ValidationFlags, Validator},
};

/// Newer formats would work as well, but in those, `naga` describes local arrays in a way that
/// Vulkan forbids: <https://github.com/gfx-rs/wgpu/issues/7696>.
const SPIRV_VERSION: (u8, u8) = (1, 4);

/// A mistake in a shader, with its file and line.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("The shader {name} is broken.\n{message}")]
pub struct ShaderError {
    pub name: String,
    pub message: String,
}

/// The engine's own shaders, with their file names.
pub(crate) const BOXES: (&str, &str) = ("boxes.wgsl", include_str!("shaders/boxes.wgsl"));
pub(crate) const LINES: (&str, &str) = ("lines.wgsl", include_str!("shaders/lines.wgsl"));
pub(crate) const MESHES: (&str, &str) = ("meshes.wgsl", include_str!("shaders/meshes.wgsl"));
pub(crate) const OVERLAY: (&str, &str) = ("overlay.wgsl", include_str!("shaders/overlay.wgsl"));
const COMMON: &str = include_str!("shaders/common.wgsl");

/// Compiles a shader together with the common functions.
pub(crate) fn compile((name, source): (&str, &str)) -> Result<Vec<u32>, ShaderError> {
    // The common part comes last, so that line numbers in errors stay right.
    let source = format!("{source}{COMMON}");
    let broken = |message| ShaderError {
        name: name.to_owned(),
        message,
    };
    let module = wgsl::parse_str(&source)
        .map_err(|error| broken(error.emit_to_string_with_path(&source, name)))?;
    let info = Validator::new(ValidationFlags::all(), Capabilities::IMMEDIATES)
        .validate(&module)
        .map_err(|error| broken(error.emit_to_string_with_path(&source, name)))?;
    let options = spv::Options {
        lang_version: SPIRV_VERSION,
        flags: spv::WriterFlags::empty(),
        ..spv::Options::default()
    };
    spv::write_vec(&module, &info, &options, None).map_err(|error| broken(error.to_string()))
}

#[cfg(test)]
mod tests {
    use hs_render::{BoxData, LineData, OverlayVertex};
    use naga::{ShaderStage, TypeInner};

    use super::*;
    use crate::meshes::{DrawData, View};

    const ALL: [(&str, &str); 4] = [BOXES, LINES, MESHES, OVERLAY];

    #[test]
    fn the_engines_shaders_compile_to_spirv_1_4() {
        for shader in ALL {
            let code = compile(shader).unwrap_or_else(|error| panic!("{error}"));
            assert_eq!(code[0], 0x0723_0203, "{}", shader.0);
            assert_eq!(code[1], 0x0001_0400, "{}", shader.0);
        }
    }

    #[test]
    fn a_mistake_is_reported_with_file_and_line() {
        let broken = "\n\n@fragment\nfn fragment() -> @location(0) vec4<f32> { return colour; }";
        let error = compile(("broken.wgsl", broken)).unwrap_err().to_string();
        assert!(error.contains("broken.wgsl:4"), "{error}");
        assert!(error.contains("colour"), "{error}");

        // This one can be read, but makes no sense.
        let wrong = "@fragment\nfn fragment() -> @location(0) vec4<f32> { return vec2(1.0); }";
        let error = compile(("wrong.wgsl", wrong)).unwrap_err().to_string();
        assert!(error.contains("wrong.wgsl:"), "{error}");
        assert!(compile(("empty.wgsl", "}")).is_err());

        // The text is fine, but two buffers cannot be in the same place.
        let twice = "@group(0) @binding(0) var<storage, read> a: array<u32>;\n\
                     @group(0) @binding(0) var<storage, read> b: array<u32>;\n\
                     @fragment fn fragment() -> @location(0) vec4<f32> {\n\
                         return vec4<f32>(f32(a[0] + b[0]));\n\
                     }";
        let error = compile(("twice.wgsl", twice)).unwrap_err().to_string();
        assert!(error.contains("twice.wgsl"), "{error}");
    }

    #[test]
    fn a_shader_that_needs_an_optional_feature_is_refused() {
        let doubles = "@group(0) @binding(0) var<storage, read_write> x: f64;\n\
                       @compute @workgroup_size(1) fn main() { x = x * x; }";
        assert!(compile(("doubles.wgsl", doubles)).is_err());
    }

    #[test]
    fn structures_have_the_same_size_in_rust_and_wgsl() {
        for (shader, name, size) in [
            (BOXES, "BoxData", size_of::<BoxData>()),
            (LINES, "LineData", size_of::<LineData>()),
            (MESHES, "DrawData", size_of::<DrawData>()),
            (MESHES, "View", size_of::<View>()),
            (OVERLAY, "OverlayVertex", size_of::<OverlayVertex>()),
        ] {
            let module = naga::front::wgsl::parse_str(&format!("{}{COMMON}", shader.1)).unwrap();
            let found = module.types.iter().find_map(|(_, ty)| match ty.inner {
                TypeInner::Struct { span, .. } if ty.name.as_deref() == Some(name) => Some(span),
                _ => None,
            });
            assert_eq!(found, Some(size as u32), "{name}");
        }
    }

    #[test]
    fn every_shader_has_both_stages_under_the_expected_names() {
        for shader in ALL {
            let module = naga::front::wgsl::parse_str(&format!("{}{COMMON}", shader.1)).unwrap();
            let mut stages: Vec<_> = (module.entry_points.iter())
                .map(|entry| (entry.stage, entry.name.as_str()))
                .collect();
            stages.sort_by_key(|(_, name)| *name);
            let expected = [
                (ShaderStage::Fragment, "fragment"),
                (ShaderStage::Vertex, "vertex"),
            ];
            assert_eq!(stages, expected, "{}", shader.0);
        }
    }
}
