//! Positions in the world.
//!
//! Each kind of position is its own type, so a chunk position cannot be passed where a voxel
//! position is expected:
//!
//! ```compile_fail,E0308
//! use hs_core::pos::{ChunkPos, VoxelPos};
//! fn dig(_: VoxelPos) {}
//! dig(ChunkPos::new(0, 0, 0).unwrap());
//! ```
//!
//! A position is checked against the world limit once, when it is created. Afterwards adding,
//! converting, and squaring distances cannot overflow.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Voxels along one edge of a chunk.
pub const CHUNK_SIZE: i64 = 32;
/// Chunks along one edge of a region.
pub const REGION_SIZE: i64 = 8;
/// Microvoxels along one edge of a voxel.
pub const MICRO_SIZE: i64 = 16;
/// Legal voxel coordinates run from `-WORLD_LIMIT` up to but not including `WORLD_LIMIT`.
pub const WORLD_LIMIT: i64 = 1 << 29;

/// The position lies outside the world.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("({x}, {y}, {z}) is outside the world: coordinates must be in {min}..{end}", min = -.limit, end = .limit)]
pub struct OutOfWorld {
    x: i64,
    y: i64,
    z: i64,
    limit: i64,
}

macro_rules! world_position {
    ($(#[$doc:meta])* $name:ident, $limit:expr) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[derive(Serialize, Deserialize)]
        #[serde(try_from = "(i64, i64, i64)", into = "(i64, i64, i64)")]
        pub struct $name {
            x: i64,
            y: i64,
            z: i64,
        }

        impl $name {
            const LIMIT: i64 = $limit;
            /// The lowest corner of the world.
            pub const MIN: Self = Self { x: -Self::LIMIT, y: -Self::LIMIT, z: -Self::LIMIT };
            /// The highest corner of the world.
            pub const MAX: Self = Self { x: Self::LIMIT - 1, y: Self::LIMIT - 1, z: Self::LIMIT - 1 };

            pub fn new(x: i64, y: i64, z: i64) -> Result<Self, OutOfWorld> {
                let legal = -Self::LIMIT..Self::LIMIT;
                if legal.contains(&x) && legal.contains(&y) && legal.contains(&z) {
                    Ok(Self { x, y, z })
                } else {
                    Err(OutOfWorld { x, y, z, limit: Self::LIMIT })
                }
            }

            pub fn x(self) -> i64 {
                self.x
            }

            pub fn y(self) -> i64 {
                self.y
            }

            pub fn z(self) -> i64 {
                self.z
            }

            /// The position moved by the given amounts, or `None` if that leaves the world.
            pub fn offset(self, dx: i64, dy: i64, dz: i64) -> Option<Self> {
                let x = self.x.checked_add(dx)?;
                let y = self.y.checked_add(dy)?;
                let z = self.z.checked_add(dz)?;
                Self::new(x, y, z).ok()
            }

            pub fn distance_squared(self, other: Self) -> i64 {
                let (dx, dy, dz) = (self.x - other.x, self.y - other.y, self.z - other.z);
                dx * dx + dy * dy + dz * dz
            }
        }

        impl TryFrom<(i64, i64, i64)> for $name {
            type Error = OutOfWorld;

            fn try_from((x, y, z): (i64, i64, i64)) -> Result<Self, OutOfWorld> {
                Self::new(x, y, z)
            }
        }

        impl From<$name> for (i64, i64, i64) {
            fn from(pos: $name) -> Self {
                (pos.x, pos.y, pos.z)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "({}, {}, {})", self.x, self.y, self.z)
            }
        }
    };
}

world_position!(
    /// A voxel in the world. One voxel is one metre.
    VoxelPos,
    WORLD_LIMIT
);
world_position!(
    /// A chunk of 32 x 32 x 32 voxels.
    ChunkPos,
    WORLD_LIMIT / CHUNK_SIZE
);
world_position!(
    /// A region of 8 x 8 x 8 chunks.
    RegionPos,
    WORLD_LIMIT / CHUNK_SIZE / REGION_SIZE
);

/// The index does not belong to any position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("there are only {count} positions, so there is none with the index {index}")]
pub struct BadIndex {
    pub index: u16,
    pub count: usize,
}

macro_rules! cell_position {
    ($(#[$doc:meta])* $name:ident, $size:expr) => {
        $(#[$doc])*
        ///
        /// Stored as an index in which `x` changes fastest, then `z`, then `y`, so horizontal
        /// layers are contiguous in memory.
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[derive(Serialize, Deserialize)]
        #[serde(try_from = "u16", into = "u16")]
        pub struct $name(u16);

        impl $name {
            const SIZE: usize = $size as usize;
            /// How many positions there are.
            pub const COUNT: usize = Self::SIZE * Self::SIZE * Self::SIZE;

            /// Returns `None` if a coordinate is too large.
            pub fn new(x: u8, y: u8, z: u8) -> Option<Self> {
                let (x, y, z) = (usize::from(x), usize::from(y), usize::from(z));
                if x >= Self::SIZE || y >= Self::SIZE || z >= Self::SIZE {
                    return None;
                }
                Self::from_index((y * Self::SIZE + z) * Self::SIZE + x)
            }

            pub fn from_index(index: usize) -> Option<Self> {
                (index < Self::COUNT).then_some(Self(index as u16))
            }

            pub fn index(self) -> usize {
                usize::from(self.0)
            }

            pub fn x(self) -> u8 {
                (self.index() % Self::SIZE) as u8
            }

            pub fn y(self) -> u8 {
                (self.index() / Self::SIZE / Self::SIZE) as u8
            }

            pub fn z(self) -> u8 {
                (self.index() / Self::SIZE % Self::SIZE) as u8
            }
        }

        impl TryFrom<u16> for $name {
            type Error = BadIndex;

            fn try_from(index: u16) -> Result<Self, BadIndex> {
                Self::from_index(index.into()).ok_or(BadIndex { index, count: Self::COUNT })
            }
        }

        impl From<$name> for u16 {
            fn from(pos: $name) -> Self {
                pos.0
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({}, {}, {})", stringify!($name), self.x(), self.y(), self.z())
            }
        }
    };
}

cell_position!(
    /// A voxel inside its chunk.
    LocalPos,
    CHUNK_SIZE
);
cell_position!(
    /// A microvoxel inside its voxel.
    MicroPos,
    MICRO_SIZE
);

impl VoxelPos {
    /// The chunk that owns this voxel.
    pub fn chunk(self) -> ChunkPos {
        ChunkPos {
            x: self.x.div_euclid(CHUNK_SIZE),
            y: self.y.div_euclid(CHUNK_SIZE),
            z: self.z.div_euclid(CHUNK_SIZE),
        }
    }

    /// Where this voxel sits inside its chunk.
    pub fn local(self) -> LocalPos {
        let within = |c: i64| c.rem_euclid(CHUNK_SIZE);
        let index = (within(self.y) * CHUNK_SIZE + within(self.z)) * CHUNK_SIZE + within(self.x);
        LocalPos(index as u16)
    }
}

impl ChunkPos {
    /// The region this chunk belongs to.
    pub fn region(self) -> RegionPos {
        RegionPos {
            x: self.x.div_euclid(REGION_SIZE),
            y: self.y.div_euclid(REGION_SIZE),
            z: self.z.div_euclid(REGION_SIZE),
        }
    }

    /// The voxel at this chunk's lowest corner.
    pub fn origin(self) -> VoxelPos {
        VoxelPos {
            x: self.x * CHUNK_SIZE,
            y: self.y * CHUNK_SIZE,
            z: self.z * CHUNK_SIZE,
        }
    }

    /// The voxel at a position inside this chunk.
    pub fn voxel(self, local: LocalPos) -> VoxelPos {
        let origin = self.origin();
        VoxelPos {
            x: origin.x + i64::from(local.x()),
            y: origin.y + i64::from(local.y()),
            z: origin.z + i64::from(local.z()),
        }
    }
}

impl RegionPos {
    /// The chunk at this region's lowest corner.
    pub fn origin(self) -> ChunkPos {
        ChunkPos {
            x: self.x * REGION_SIZE,
            y: self.y * REGION_SIZE,
            z: self.z * REGION_SIZE,
        }
    }
}

/// One of the six sides of a voxel, named after the direction it faces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Face {
    XNeg,
    XPos,
    YNeg,
    YPos,
    ZNeg,
    ZPos,
}

impl Face {
    pub const ALL: [Self; 6] = [
        Self::XNeg,
        Self::XPos,
        Self::YNeg,
        Self::YPos,
        Self::ZNeg,
        Self::ZPos,
    ];

    /// The step to the voxel on the other side of this face.
    pub fn normal(self) -> [i64; 3] {
        match self {
            Self::XNeg => [-1, 0, 0],
            Self::XPos => [1, 0, 0],
            Self::YNeg => [0, -1, 0],
            Self::YPos => [0, 1, 0],
            Self::ZNeg => [0, 0, -1],
            Self::ZPos => [0, 0, 1],
        }
    }
}

/// Identifies a space. Unusual places can be separate spaces joined by portals.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct SpaceId(pub u32);

impl SpaceId {
    /// The ordinary world.
    pub const DEFAULT: Self = Self(0);
}

/// A position together with the space it is in. Anything stored or looked up across the whole
/// world uses this as its key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct InSpace<T> {
    pub space: SpaceId,
    pub pos: T,
}

impl InSpace<VoxelPos> {
    pub fn chunk(self) -> InSpace<ChunkPos> {
        InSpace {
            space: self.space,
            pos: self.pos.chunk(),
        }
    }
}

impl<T: fmt::Display> fmt::Display for InSpace<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} in space {}", self.pos, self.space.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn voxel(x: i64, y: i64, z: i64) -> VoxelPos {
        VoxelPos::new(x, y, z).unwrap()
    }

    /// Any legal coordinate, with chunk, region, and world borders far more likely than chance.
    fn coordinate() -> impl Strategy<Value = i64> {
        prop_oneof![
            -WORLD_LIMIT..WORLD_LIMIT,
            (-20i64..20, -2i64..=2).prop_map(|(n, d)| n * 32 + d),
            (-20i64..20, -2i64..=2).prop_map(|(n, d)| n * 256 + d),
            -WORLD_LIMIT..-WORLD_LIMIT + 300,
            WORLD_LIMIT - 300..WORLD_LIMIT,
        ]
    }

    fn any_voxel() -> impl Strategy<Value = VoxelPos> {
        (coordinate(), coordinate(), coordinate()).prop_map(|(x, y, z)| voxel(x, y, z))
    }

    #[test]
    fn negative_voxels_round_down_to_their_chunk() {
        for (x, chunk, local) in [
            (0, 0, 0),
            (31, 0, 31),
            (32, 1, 0),
            (-1, -1, 31),
            (-32, -1, 0),
            (-33, -2, 31),
        ] {
            let v = voxel(x, 0, 0);
            assert_eq!((v.chunk().x(), v.local().x()), (chunk, local), "x = {x}");
            let v = voxel(0, x, 0);
            assert_eq!((v.chunk().y(), v.local().y()), (chunk, local), "y = {x}");
            let v = voxel(0, 0, x);
            assert_eq!((v.chunk().z(), v.local().z()), (chunk, local), "z = {x}");
        }
    }

    #[test]
    fn negative_chunks_round_down_to_their_region() {
        for (c, region) in [(0, 0), (7, 0), (8, 1), (-1, -1), (-8, -1), (-9, -2)] {
            let r = ChunkPos::new(c, c, c).unwrap().region();
            assert_eq!((r.x(), r.y(), r.z()), (region, region, region), "{c}");
        }
    }

    #[test]
    fn the_world_ends_exactly_at_its_limit() {
        let (low, high) = (-WORLD_LIMIT, WORLD_LIMIT - 1);
        assert_eq!(VoxelPos::new(low, low, low), Ok(VoxelPos::MIN));
        assert_eq!(VoxelPos::new(high, high, high), Ok(VoxelPos::MAX));
        for bad in [low - 1, high + 1, i64::MIN, i64::MAX] {
            assert!(VoxelPos::new(bad, 0, 0).is_err(), "x = {bad}");
            assert!(VoxelPos::new(0, bad, 0).is_err(), "y = {bad}");
            assert!(VoxelPos::new(0, 0, bad).is_err(), "z = {bad}");
        }
    }

    #[test]
    fn world_border_lines_up_with_chunks_and_regions() {
        assert_eq!(VoxelPos::MIN.chunk(), ChunkPos::MIN);
        assert_eq!(VoxelPos::MAX.chunk(), ChunkPos::MAX);
        assert_eq!(ChunkPos::MIN.region(), RegionPos::MIN);
        assert_eq!(ChunkPos::MAX.region(), RegionPos::MAX);
        assert_eq!(VoxelPos::MIN.local(), LocalPos::new(0, 0, 0).unwrap());
        assert_eq!(VoxelPos::MAX.local(), LocalPos::new(31, 31, 31).unwrap());
    }

    #[test]
    fn the_error_names_the_position_and_the_limit() {
        let message = VoxelPos::new(1 << 40, 2, -3).unwrap_err().to_string();
        assert_eq!(
            message,
            "(1099511627776, 2, -3) is outside the world: \
             coordinates must be in -536870912..536870912"
        );
    }

    #[test]
    fn a_chunk_owns_all_of_its_voxels() {
        for chunk in [
            ChunkPos::MIN,
            ChunkPos::new(-1, 0, 1).unwrap(),
            ChunkPos::MAX,
        ] {
            for index in 0..LocalPos::COUNT {
                let local = LocalPos::from_index(index).unwrap();
                let v = chunk.voxel(local);
                assert_eq!((v.chunk(), v.local()), (chunk, local));
            }
        }
    }

    #[test]
    fn extreme_offsets_leave_the_world_without_overflowing() {
        for start in [VoxelPos::MIN, voxel(0, 0, 0), VoxelPos::MAX] {
            for by in [i64::MIN, i64::MAX] {
                assert_eq!(start.offset(by, 0, 0), None);
                assert_eq!(start.offset(0, by, 0), None);
                assert_eq!(start.offset(0, 0, by), None);
            }
        }
        assert_eq!(VoxelPos::MAX.offset(1, 0, 0), None);
        assert_eq!(VoxelPos::MIN.offset(0, 0, -1), None);
    }

    #[test]
    fn distance_between_opposite_corners_does_not_overflow() {
        let edge = i128::from(2 * WORLD_LIMIT - 1);
        let distance = VoxelPos::MIN.distance_squared(VoxelPos::MAX);
        assert_eq!(i128::from(distance), 3 * edge * edge);
        assert_eq!(voxel(1, 2, 3).distance_squared(voxel(4, 6, 15)), 169);
    }

    #[test]
    fn horizontal_layers_are_contiguous() {
        let index = |x, y, z| LocalPos::new(x, y, z).unwrap().index();
        assert_eq!(
            (index(1, 0, 0), index(0, 0, 1), index(0, 1, 0)),
            (1, 32, 1024)
        );
        let index = |x, y, z| MicroPos::new(x, y, z).unwrap().index();
        assert_eq!(
            (index(1, 0, 0), index(0, 0, 1), index(0, 1, 0)),
            (1, 16, 256)
        );
    }

    #[test]
    fn cell_positions_cover_every_index_once() {
        let mut next = 0;
        for y in 0..16 {
            for z in 0..16 {
                for x in 0..16 {
                    let pos = MicroPos::new(x, y, z).unwrap();
                    assert_eq!((pos.x(), pos.y(), pos.z()), (x, y, z));
                    assert_eq!(pos.index(), next);
                    assert_eq!(MicroPos::from_index(next), Some(pos));
                    next += 1;
                }
            }
        }
        assert_eq!(next, MicroPos::COUNT);
    }

    #[test]
    fn cell_positions_reject_what_does_not_fit() {
        assert_eq!(LocalPos::new(32, 0, 0), None);
        assert_eq!(LocalPos::new(0, 32, 0), None);
        assert_eq!(LocalPos::new(0, 0, 255), None);
        assert_eq!(MicroPos::new(16, 0, 0), None);
        assert_eq!(LocalPos::from_index(LocalPos::COUNT), None);
        assert_eq!(LocalPos::from_index(usize::MAX), None);
        assert_eq!(MicroPos::from_index(MicroPos::COUNT), None);
    }

    #[test]
    fn positions_are_readable_in_messages() {
        let pos = ChunkPos::new(-1, 0, 22).unwrap();
        assert_eq!(pos.to_string(), "(-1, 0, 22)");
        let space = SpaceId(3);
        assert_eq!(InSpace { space, pos }.to_string(), "(-1, 0, 22) in space 3");
    }

    #[test]
    fn a_position_outside_the_world_cannot_be_received() {
        let at = InSpace {
            space: SpaceId(2),
            pos: ChunkPos::new(-5, 0, 7).unwrap(),
        };
        let text = serde_json::to_string(&at).unwrap();
        assert_eq!(
            serde_json::from_str::<InSpace<ChunkPos>>(&text).unwrap(),
            at
        );
        let end = ChunkPos::MAX.x() + 1;
        let error = serde_json::from_str::<ChunkPos>(&format!("[0,{end},0]")).unwrap_err();
        assert!(error.to_string().contains("outside the world"), "{error}");
        let error = serde_json::from_str::<VoxelPos>(&format!("[{},0,0]", i64::MIN)).unwrap_err();
        assert!(error.to_string().contains("outside the world"), "{error}");
    }

    #[test]
    fn a_position_outside_its_voxel_cannot_be_received() {
        let pos = MicroPos::new(1, 15, 7).unwrap();
        let text = serde_json::to_string(&pos).unwrap();
        assert_eq!(serde_json::from_str::<MicroPos>(&text).unwrap(), pos);
        assert_eq!(serde_json::from_str::<MicroPos>("4095").unwrap().x(), 15);
        let error = serde_json::from_str::<MicroPos>("4096").unwrap_err();
        assert!(error.to_string().contains("only 4096"), "{error}");
    }

    #[test]
    fn faces_point_in_six_different_directions() {
        assert_eq!(Face::YPos.normal(), [0, 1, 0]);
        assert_eq!(Face::XNeg.normal(), [-1, 0, 0]);
        let normals = Face::ALL.map(Face::normal);
        for normal in normals {
            assert_eq!(normal.iter().map(|n| n.abs()).sum::<i64>(), 1);
            assert!(normals.contains(&normal.map(|n| -n)));
        }
        assert_eq!(std::collections::HashSet::from(normals).len(), 6);
    }

    #[test]
    fn the_same_position_in_two_spaces_is_two_keys() {
        let pos = ChunkPos::new(1, 2, 3).unwrap();
        let here = InSpace {
            space: SpaceId::DEFAULT,
            pos,
        };
        let there = InSpace {
            space: SpaceId(1),
            pos,
        };
        assert_eq!(
            std::collections::HashSet::from([here, there, here]).len(),
            2
        );
    }

    proptest! {
        #[test]
        fn a_voxel_is_found_again_through_its_chunk(v in any_voxel()) {
            prop_assert_eq!(v.chunk().voxel(v.local()), v);
        }

        #[test]
        fn origins_are_the_lowest_corner(v in any_voxel()) {
            let chunk = v.chunk();
            prop_assert_eq!(chunk.origin().chunk(), chunk);
            prop_assert_eq!(chunk.origin().local().index(), 0);
            let region = chunk.region();
            prop_assert_eq!(region.origin().region(), region);
            prop_assert!(region.origin() <= chunk && chunk.x() - region.origin().x() < REGION_SIZE);
        }

        #[test]
        fn offset_agrees_with_plain_addition(
            v in any_voxel(), dx in -70i64..70, dy in -70i64..70, dz in -70i64..70,
        ) {
            let expected = VoxelPos::new(v.x() + dx, v.y() + dy, v.z() + dz).ok();
            prop_assert_eq!(v.offset(dx, dy, dz), expected);
        }

        #[test]
        fn distance_is_the_same_both_ways(a in any_voxel(), b in any_voxel()) {
            prop_assert_eq!(a.distance_squared(b), b.distance_squared(a));
            prop_assert_eq!(a.distance_squared(a), 0);
        }
    }
}
