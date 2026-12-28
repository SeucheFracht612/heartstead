use std::{
    f32::consts::{FRAC_PI_2, PI},
    ops::Range,
};

use glam::{Vec3, Vec4};
use hs_core::pos::{SpaceId, VoxelPos, WORLD_LIMIT};
use hs_render::{
    Box3, Camera, Checker, Color, Frame, ImageChange, ImageChanges, ImageId, Line, Overlay,
    OverlayPart, OverlayVertex, Point, Prepared, Refused, limits,
};
use proptest::prelude::*;

const SIZE: [u32; 2] = [800, 600];
const RED: Color = Color([200, 10, 10]);

fn point(x: i64, y: i64, z: i64, offset: Vec3) -> Point {
    Point {
        voxel: VoxelPos::new(x, y, z).unwrap(),
        offset,
    }
}

/// An empty picture from the middle of voxel (0, 0, 0), looking along -z.
fn empty() -> Frame {
    Frame {
        camera: Camera {
            space: SpaceId::DEFAULT,
            at: point(0, 0, 0, Vec3::splat(0.5)),
            yaw: 0.0,
            pitch: 0.0,
            fov: 1.2,
        },
        background: Color([0, 0, 0]),
        meshes: vec![],
        boxes: vec![],
        lines: vec![],
        overlay: Overlay::default(),
    }
}

fn a_box() -> Box3 {
    Box3 {
        at: point(1, 2, 3, Vec3::ZERO),
        size: Vec3::ONE,
        color: RED,
    }
}

fn a_line() -> Line {
    Line {
        from: point(0, 0, 0, Vec3::ZERO),
        to: point(1, 2, 3, Vec3::ONE),
        color: RED,
    }
}

/// A frame with one overlay triangle that uses image 7.
fn with_triangle() -> Frame {
    let vertex = |x, y| OverlayVertex {
        pos: [x, y],
        uv: [0.0, 0.0],
        color: [255; 4],
    };
    let mut frame = empty();
    frame.overlay = Overlay {
        vertices: vec![vertex(0.0, 0.0), vertex(9.0, 0.0), vertex(0.0, 9.0)],
        indices: vec![0, 1, 2],
        parts: vec![OverlayPart {
            clip: [0.0, 0.0, 800.0, 600.0],
            image: ImageId(7),
            indices: 0..3,
        }],
    };
    frame
}

fn image(id: u64, at: Option<[u32; 2]>, size: [u32; 2]) -> ImageChange {
    ImageChange {
        image: ImageId(id),
        at,
        size,
        pixels: vec![[255; 4]; size[0] as usize * size[1] as usize],
    }
}

fn set(changes: Vec<ImageChange>) -> ImageChanges {
    ImageChanges {
        set: changes,
        remove: vec![],
    }
}

fn remove(id: u64) -> ImageChanges {
    ImageChanges {
        set: vec![],
        remove: vec![ImageId(id)],
    }
}

/// Knows image 7, which has 16 x 8 pixels.
fn checker() -> Checker {
    let mut checker = Checker::default();
    checker.images(&set(vec![image(7, None, [16, 8])])).unwrap();
    checker
}

fn check(frame: &Frame) -> Result<Prepared, Refused> {
    let mut out = Prepared::default();
    checker().frame(frame, SIZE, &mut out)?;
    Ok(out)
}

/// Where a point relative to the camera ends up: across, up, and depth.
fn seen(frame: &Frame, at: Vec3) -> Vec3 {
    let at: Vec4 = check(frame).unwrap().matrix() * at.extend(1.0);
    at.truncate() / at.w
}

#[test]
fn the_camera_looks_where_it_says() {
    let mut frame = empty();
    for (yaw, pitch, direction) in [
        (0.0, 0.0, Vec3::NEG_Z),
        (FRAC_PI_2, 0.0, Vec3::X),
        (-FRAC_PI_2, 0.0, Vec3::NEG_X),
        (0.0, FRAC_PI_2, Vec3::Y),
        (0.7, -0.4, Vec3::new(0.593, -0.389, -0.704)),
    ] {
        (frame.camera.yaw, frame.camera.pitch) = (yaw, pitch);
        let found = frame.camera.direction();
        assert!(found.distance(direction) < 1e-3, "{found} for {direction}");
        let centre = seen(&frame, direction * 5.0);
        assert!(centre.truncate().length() < 1e-2, "{centre}");
    }
}

#[test]
fn right_is_right_up_is_up_and_near_covers_far() {
    let frame = empty();
    assert!(seen(&frame, Vec3::new(1.0, 0.0, -5.0)).x > 0.1);
    assert!(seen(&frame, Vec3::new(0.0, 1.0, -5.0)).y > 0.1);

    let depth = |distance: f32| seen(&frame, Vec3::new(0.0, 0.0, -distance)).z;
    assert!((depth(0.05) - 1.0).abs() < 1e-5);
    let depths = [0.05, 0.5, 5.0, 500.0, 50_000.0, 5_000_000.0].map(depth);
    assert!(depths.is_sorted_by(|a, b| a > b), "{depths:?}");
    assert!(depths[5] > 0.0);
}

#[test]
fn the_picture_is_not_stretched() {
    let frame = empty();
    let (across, up) = (
        seen(&frame, Vec3::new(1.0, 0.0, -5.0)).x * SIZE[0] as f32,
        seen(&frame, Vec3::new(0.0, 1.0, -5.0)).y * SIZE[1] as f32,
    );
    assert!((across - up).abs() < 1e-2, "{across} and {up}");
}

#[test]
fn positions_become_relative_to_the_camera() {
    let mut frame = empty();
    frame.camera.at = point(10, 20, 30, Vec3::new(0.25, 0.5, 0.75));
    frame.boxes = vec![Box3 {
        at: point(12, 19, 30, Vec3::new(0.5, 0.0, 0.0)),
        size: Vec3::new(1.0, 2.0, 3.0),
        color: RED,
    }];
    frame.lines = vec![Line {
        from: point(10, 20, 30, Vec3::ZERO),
        to: point(11, 20, 30, Vec3::ZERO),
        color: RED,
    }];
    let out = check(&frame).unwrap();
    let found = out.boxes()[0];
    assert_eq!(found.low, [2.25, -1.5, -0.75]);
    assert_eq!(found.size, [1.0, 2.0, 3.0]);
    assert_eq!(found.color, [200, 10, 10, 255]);
    let found = out.lines()[0];
    assert_eq!(found.from, [-0.25, -0.5, -0.75]);
    assert_eq!(found.to, [0.75, -0.5, -0.75]);
    assert_eq!(found.color, [200, 10, 10, 255]);
}

fn offset() -> impl Strategy<Value = Vec3> {
    (0f32..1.0, 0f32..1.0, 0f32..1.0).prop_map(Vec3::from)
}

fn near_point() -> impl Strategy<Value = Point> {
    (-200i64..200, -200i64..200, -200i64..200, offset())
        .prop_map(|(x, y, z, offset)| point(x, y, z, offset))
}

fn scene() -> impl Strategy<Value = Frame> {
    let boxes = prop::collection::vec((near_point(), offset()), 0..20);
    let lines = prop::collection::vec((near_point(), near_point()), 0..20);
    let camera = (near_point(), -7f32..7.0, -1.5f32..1.5, 0.5f32..2.0);
    (camera, boxes, lines).prop_map(|((at, yaw, pitch, fov), boxes, lines)| {
        let mut frame = empty();
        frame.camera = Camera {
            space: SpaceId::DEFAULT,
            at,
            yaw,
            pitch,
            fov,
        };
        frame.boxes = (boxes.into_iter())
            .map(|(at, size)| Box3 {
                at,
                size,
                color: RED,
            })
            .collect();
        frame.lines = (lines.into_iter())
            .map(|(from, to)| Line {
                from,
                to,
                color: RED,
            })
            .collect();
        frame
    })
}

fn moved(mut frame: Frame, by: (i64, i64, i64)) -> Frame {
    let shift = |point: &mut Point| {
        point.voxel = point.voxel.offset(by.0, by.1, by.2).unwrap();
    };
    shift(&mut frame.camera.at);
    frame.boxes.iter_mut().for_each(|b| shift(&mut b.at));
    for line in &mut frame.lines {
        shift(&mut line.from);
        shift(&mut line.to);
    }
    frame
}

proptest! {
    #[test]
    fn the_same_view_gives_the_same_numbers_anywhere(
        frame in scene(),
        edges in prop::array::uniform3(prop::bool::ANY),
        inward in 200i64..100_000,
    ) {
        let place = edges.map(|high| if high { WORLD_LIMIT - inward } else { inward - WORLD_LIMIT });
        let here = check(&frame).unwrap();
        prop_assert_eq!(here.boxes().len(), frame.boxes.len());
        prop_assert_eq!(here.lines().len(), frame.lines.len());
        let there = check(&moved(frame, place.into())).unwrap();
        prop_assert_eq!(here, there);
    }
}

#[test]
fn nothing_is_left_from_the_frame_before() {
    let mut frame = with_triangle();
    frame.boxes = vec![a_box(); 3];
    frame.lines = vec![a_line(); 3];
    let mut out = Prepared::default();
    checker().frame(&frame, SIZE, &mut out).unwrap();
    assert_eq!(
        (out.boxes().len(), out.lines().len(), out.parts().len()),
        (3, 3, 1)
    );
    checker().frame(&empty(), SIZE, &mut out).unwrap();
    assert_eq!(out, check(&empty()).unwrap());
}

#[test]
fn a_frame_may_be_full_but_not_fuller() {
    type Fill = fn(&mut Frame, usize);
    let lists: [(&str, usize, Fill); 5] = [
        ("boxes", limits::BOXES, |f, n| f.boxes = vec![a_box(); n]),
        ("lines", limits::LINES, |f, n| f.lines = vec![a_line(); n]),
        ("overlay vertices", limits::OVERLAY_VERTICES, |f, n| {
            f.overlay.vertices.resize(n, f.overlay.vertices[0]);
        }),
        ("overlay indices", limits::OVERLAY_INDICES, |f, n| {
            f.overlay.indices.resize(n, 0);
        }),
        ("overlay parts", limits::OVERLAY_PARTS, |f, n| {
            f.overlay.parts.resize(n, f.overlay.parts[0].clone());
        }),
    ];
    for (what, limit, fill) in lists {
        let mut frame = with_triangle();
        fill(&mut frame, limit);
        assert!(check(&frame).is_ok(), "{what}");
        fill(&mut frame, limit + 1);
        let refused = Refused::TooMany {
            what,
            count: limit as u64 + 1,
            limit: limit as u64,
        };
        assert_eq!(check(&frame), Err(refused), "{what}");
    }
}

#[test]
fn broken_numbers_are_refused_wherever_they_are() {
    type Break = fn(&mut Frame, f32);
    let places: [(&str, Break); 11] = [
        ("camera offset", |f, x| f.camera.at.offset.y = x),
        ("yaw", |f, x| f.camera.yaw = x),
        ("pitch", |f, x| f.camera.pitch = x),
        ("field of view", |f, x| f.camera.fov = x),
        ("box offset", |f, x| f.boxes[1].at.offset.z = x),
        ("box size", |f, x| f.boxes[1].size.x = x),
        ("line start", |f, x| f.lines[1].from.offset.x = x),
        ("line end", |f, x| f.lines[1].to.offset.z = x),
        ("vertex position", |f, x| f.overlay.vertices[1].pos[1] = x),
        ("vertex image position", |f, x| {
            f.overlay.vertices[1].uv[0] = x
        }),
        ("visible area", |f, x| f.overlay.parts[0].clip[2] = x),
    ];
    for (place, set) in places {
        for number in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut frame = with_triangle();
            frame.boxes = vec![a_box(); 2];
            frame.lines = vec![a_line(); 2];
            assert!(check(&frame).is_ok());
            set(&mut frame, number);
            let refused = check(&frame).unwrap_err();
            assert!(matches!(refused, Refused::OutOfRange { .. }), "{place}");
        }
    }
}

#[test]
fn numbers_out_of_range_are_refused() {
    let camera = |change: fn(&mut Camera, f32), good: &[f32], bad: &[f32]| {
        for (numbers, fine) in [(good, true), (bad, false)] {
            for &number in numbers {
                let mut frame = empty();
                change(&mut frame.camera, number);
                assert_eq!(check(&frame).is_ok(), fine, "{number}");
            }
        }
    };
    camera(|c, x| c.at.offset.x = x, &[0.0, 1.0], &[-0.01, 1.01]);
    camera(|c, x| c.yaw = x, &[-40.0, 40.0], &[1e9]);
    camera(|c, x| c.pitch = x, &[-FRAC_PI_2, FRAC_PI_2], &[-1.6, 1.6]);
    camera(|c, x| c.fov = x, &[0.1, 3.0], &[0.0, -1.0, PI]);

    let shape = |change: fn(&mut Box3, f32), good: &[f32], bad: &[f32]| {
        for (numbers, fine) in [(good, true), (bad, false)] {
            for &number in numbers {
                let mut frame = empty();
                frame.boxes = vec![a_box()];
                change(&mut frame.boxes[0], number);
                assert_eq!(check(&frame).is_ok(), fine, "{number}");
            }
        }
    };
    let far = limits::OFFSET;
    shape(|b, x| b.size.y = x, &[0.0, far], &[-0.01, far + 1.0]);
    shape(
        |b, x| b.at.offset.y = x,
        &[-far, far],
        &[-far - 1.0, far + 1.0],
    );
}

#[test]
fn an_error_says_what_is_wrong_and_where() {
    let mut frame = empty();
    frame.boxes = vec![a_box(); 5];
    frame.boxes[3].size.x = f32::NAN;
    assert_eq!(
        check(&frame).unwrap_err().to_string(),
        "the size of box number 3 is out of range"
    );
}

#[test]
fn a_triangle_uses_only_what_exists() {
    let refused = |change: fn(&mut Overlay)| {
        let mut frame = with_triangle();
        change(&mut frame.overlay);
        check(&frame).unwrap_err()
    };
    assert!(check(&with_triangle()).is_ok());
    assert_eq!(
        refused(|o| o.parts[0].image = ImageId(8)),
        Refused::UnknownImage(ImageId(8))
    );
    refused(|o| o.indices[2] = 3);
    refused(|o| o.parts[0].indices = 0..6);
    refused(|o| o.parts[0].indices = 0..2);
    refused(|o| o.parts[0].indices = Range { start: 3, end: 0 });
    refused(|o| o.parts[0].indices = 0..u32::MAX);
}

#[test]
fn the_visible_area_ends_with_the_picture() {
    let clip = |clip: [f32; 4]| {
        let mut frame = with_triangle();
        frame.overlay.parts[0].clip = clip;
        let parts = check(&frame).unwrap().parts().to_vec();
        parts.first().map(|part| part.clip)
    };
    assert_eq!(clip([10.0, 20.0, 110.0, 220.0]), Some([10, 20, 100, 200]));
    assert_eq!(clip([-50.0, -1e30, 1e30, 700.0]), Some([0, 0, 800, 600]));
    // A pixel that is only partly inside is drawn.
    assert_eq!(clip([10.6, 20.0, 12.1, 21.0]), Some([10, 20, 3, 1]));
    // Nothing to see.
    assert_eq!(clip([800.0, 0.0, 900.0, 600.0]), None);
    assert_eq!(clip([-90.0, 0.0, -10.0, 600.0]), None);
    assert_eq!(clip([50.0, 50.0, 40.0, 60.0]), None);
}

#[test]
fn a_picture_without_size_is_no_problem() {
    let mut frame = with_triangle();
    frame.boxes = vec![a_box()];
    let mut out = Prepared::default();
    for size in [[0, 0], [0, 600], [800, 0]] {
        checker().frame(&frame, size, &mut out).unwrap();
        assert!(out.matrix().is_finite());
        assert!(out.parts().is_empty());
    }
}

#[test]
fn images_can_be_created_changed_replaced_and_removed() {
    let mut checker = checker();
    let mut out = Prepared::default();
    checker
        .images(&set(vec![image(7, Some([10, 5]), [6, 3])]))
        .unwrap();
    checker
        .images(&set(vec![image(7, None, [64, 64])]))
        .unwrap();
    checker
        .images(&set(vec![image(7, Some([0, 0]), [64, 64])]))
        .unwrap();
    checker.frame(&with_triangle(), SIZE, &mut out).unwrap();
    checker.images(&remove(7)).unwrap();
    assert_eq!(
        checker.frame(&with_triangle(), SIZE, &mut out),
        Err(Refused::UnknownImage(ImageId(7)))
    );
    assert_eq!(
        checker.images(&remove(7)),
        Err(Refused::UnknownImage(ImageId(7)))
    );
}

#[test]
fn an_image_can_be_created_and_changed_at_once() {
    let mut checker = checker();
    let changes = set(vec![image(1, None, [4, 4]), image(1, Some([2, 2]), [2, 2])]);
    checker.images(&changes).unwrap();
    checker.images(&remove(1)).unwrap();
}

#[test]
fn wrong_changes_to_images_are_refused() {
    let id = ImageId(7);
    let edge = limits::IMAGE_EDGE;
    // As if it had enough pixels, without reserving memory for them.
    let claims = |size| ImageChange {
        size,
        ..image(7, None, [1, 1])
    };
    let mut missing = image(7, None, [4, 4]);
    missing.pixels.pop();
    for (change, refused) in [
        (image(7, Some([11, 0]), [6, 1]), Refused::OutsideImage(id)),
        (image(7, Some([0, 8]), [1, 1]), Refused::OutsideImage(id)),
        (
            image(7, Some([u32::MAX, 0]), [2, 1]),
            Refused::OutsideImage(id),
        ),
        (
            image(8, Some([0, 0]), [1, 1]),
            Refused::UnknownImage(ImageId(8)),
        ),
        (missing, Refused::PixelCount(id)),
    ] {
        assert_eq!(checker().images(&set(vec![change])), Err(refused));
    }
    for size in [[0, 4], [4, 0], [edge + 1, 1], [1, edge + 1]] {
        assert_eq!(
            checker().images(&set(vec![claims(size)])),
            Err(Refused::ImageSize { image: id, size })
        );
    }
}

#[test]
fn there_is_a_limit_for_the_number_and_the_total_size_of_images() {
    let mut checker = checker();
    let many = |n: usize| {
        set((1000..1000 + n as u64)
            .map(|i| image(i, None, [1, 1]))
            .collect())
    };
    let refused = |count: usize| Refused::TooMany {
        what: "images",
        count: count as u64,
        limit: limits::IMAGES as u64,
    };
    assert_eq!(
        checker.images(&many(limits::IMAGES)),
        Err(refused(limits::IMAGES + 1))
    );
    checker.images(&many(limits::IMAGES - 1)).unwrap();

    let mut checker = Checker::default();
    let edge = limits::IMAGE_EDGE;
    let big = |id| image(id, None, [edge, edge]);
    checker.images(&set(vec![big(1), big(2)])).unwrap();
    // Replacing one does not count twice.
    checker.images(&set(vec![big(2)])).unwrap();
    assert!(matches!(
        checker.images(&set(vec![image(3, None, [1, 1])])),
        Err(Refused::TooMany {
            what: "pixels in images",
            ..
        })
    ));
}

#[test]
fn a_refused_change_changes_nothing() {
    let mut checker = checker();
    let mut out = Prepared::default();
    let mut changes = set(vec![image(1, None, [4, 4]), image(7, None, [2, 2])]);
    changes.remove = vec![ImageId(7), ImageId(99)];
    assert_eq!(
        checker.images(&changes),
        Err(Refused::UnknownImage(ImageId(99)))
    );
    assert_eq!(
        checker.images(&remove(1)),
        Err(Refused::UnknownImage(ImageId(1)))
    );
    checker
        .images(&set(vec![image(7, Some([15, 7]), [1, 1])]))
        .unwrap();
    checker.frame(&with_triangle(), SIZE, &mut out).unwrap();
}

#[test]
fn an_image_needs_exactly_one_colour_per_pixel() {
    for count in [0, 5, 7, 12] {
        let change = ImageChange {
            image: ImageId(1),
            at: None,
            size: [3, 2],
            pixels: vec![[0; 4]; count],
        };
        let refused = Checker::default().images(&ImageChanges {
            set: vec![change],
            remove: vec![],
        });
        assert_eq!(refused, Err(Refused::PixelCount(ImageId(1))), "{count}");
    }
}
