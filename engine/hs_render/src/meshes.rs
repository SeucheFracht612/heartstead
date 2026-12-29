//! Which meshes exist, and which parts of them can be seen in a frame.

use std::{collections::HashMap, ops::Range, sync::Arc};

use glam::{Mat4, Vec3, Vec4};
use hs_core::pos::{CHUNK_SIZE, ChunkPos, Face};

use crate::{
    Camera, Mesh, Prepared, Refused,
    check::{at_most, limits},
    room::{Place, Room},
};

/// Names a mesh. The client chooses the numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MeshId(pub u64);

/// Meshes that the renderer should keep or forget. They only appear once a frame lists them.
#[derive(Debug, Clone, Default)]
pub struct MeshChanges {
    /// None of them may exist yet.
    pub add: Vec<(MeshId, Arc<Mesh>)>,
    /// Happens afterwards, so the additions cannot use this room yet.
    pub remove: Vec<MeshId>,
}

impl MeshChanges {
    pub fn is_empty(&self) -> bool {
        self.add.is_empty() && self.remove.is_empty()
    }
}

/// Shows a mesh at the place of a chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeshAt {
    pub mesh: MeshId,
    pub chunk: ChunkPos,
}

/// Some quads on one side of a mesh, all of them in the same block of memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeshDraw {
    /// From the camera's voxel to the lowest voxel of the chunk.
    pub origin: [i32; 3],
    pub face: Face,
    pub block: u32,
    /// At most [`limits::DRAW_QUADS`].
    pub quads: Range<u32>,
}

/// What the checker remembers about a mesh.
#[derive(Debug, Clone)]
struct Known {
    place: Place,
    /// Which quads of the block belong to each side.
    sides: [Range<u32>; 6],
    /// How many draws it takes to show all of it.
    draws: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct Meshes {
    known: HashMap<MeshId, Known>,
    room: Room,
}

impl Default for Meshes {
    fn default() -> Self {
        Self {
            known: HashMap::new(),
            room: Room::new(limits::MESH_BLOCKS, limits::MESH_BLOCK_QUADS),
        }
    }
}

impl Meshes {
    pub fn place(&self, mesh: MeshId) -> Option<Place> {
        Some(self.known.get(&mesh)?.place)
    }

    /// Either all changes happen, or none.
    pub fn change(&mut self, changes: &MeshChanges) -> Result<(), Refused> {
        let mut added = 0;
        let mut result = changes.add.iter().try_for_each(|(id, mesh)| {
            self.add(*id, mesh)?;
            added += 1;
            Ok(())
        });
        if result.is_ok() {
            let mut remove = changes.remove.clone();
            remove.sort_unstable();
            let twice = remove.windows(2).find(|pair| pair[0] == pair[1]);
            let unknown = remove.iter().find(|id| !self.known.contains_key(id));
            if let Some(&id) = twice.map(|pair| &pair[0]).or(unknown) {
                result = Err(Refused::UnknownMesh(id));
            }
        }
        let remove = match result {
            Ok(()) => &changes.remove,
            Err(_) => &changes.add[..added].iter().map(|(id, _)| *id).collect(),
        };
        for id in remove {
            if let Some(known) = self.known.remove(id) {
                self.room.give_back(known.place);
            }
        }
        result
    }

    fn add(&mut self, id: MeshId, mesh: &Mesh) -> Result<(), Refused> {
        if self.known.contains_key(&id) {
            return Err(Refused::MeshExists(id));
        }
        let count = mesh.quads().len() as u32;
        let place = self.room.take(count).ok_or(Refused::NoRoom(id))?;
        let sides = Face::ALL.map(|face| {
            let Range { start, end } = mesh.range(face);
            place.start + start..place.start + end
        });
        let draws = sides
            .iter()
            .map(|side| side.len().div_ceil(limits::DRAW_QUADS));
        let known = Known {
            place,
            draws: draws.sum(),
            sides,
        };
        self.known.insert(id, known);
        Ok(())
    }

    /// Finds everything that could be visible, and sorts it by block and then from near to far.
    pub fn draws(
        &self,
        meshes: &[MeshAt],
        camera: &Camera,
        matrix: &Mat4,
        out: &mut Prepared,
    ) -> Result<(), Refused> {
        let view = View::new(camera, matrix);
        let mut count = 0;
        out.near.clear();
        for (index, at) in meshes.iter().enumerate() {
            let known = (self.known.get(&at.mesh)).ok_or(Refused::UnknownMesh(at.mesh))?;
            count += known.draws.max(1);
            let origin = view.origin(at.chunk);
            if known.draws > 0 && view.sees(origin) {
                let distance = origin.map(|n| i64::from(n) + CHUNK_SIZE / 2);
                let distance = distance.iter().map(|n| n * n).sum::<i64>();
                out.near.push((known.place.block, distance, index as u32));
            }
        }
        at_most("parts of meshes", count as u64, limits::MESH_DRAWS as u64)?;
        out.near.sort_unstable();
        out.draws.clear();
        for &(block, _, index) in &out.near {
            let at = &meshes[index as usize];
            let origin = view.origin(at.chunk);
            for (face, side) in Face::ALL.into_iter().zip(&self.known[&at.mesh].sides) {
                if !view.faces(origin, face) {
                    continue;
                }
                for start in side.clone().step_by(limits::DRAW_QUADS) {
                    let end = side.end.min(start + limits::DRAW_QUADS as u32);
                    out.draws.push(MeshDraw {
                        origin,
                        face,
                        block,
                        quads: start..end,
                    });
                }
            }
        }
        Ok(())
    }
}

/// What the camera can see. Positions are relative to the camera's voxel.
struct View {
    voxel: [i64; 3],
    offset: Vec3,
    /// Point inwards from the edges of the picture. Nothing behind the camera is inside of all four.
    normals: [Vec3; 4],
}

impl View {
    fn new(camera: &Camera, matrix: &Mat4) -> Self {
        let [across, up, _, forward] = [0, 1, 2, 3].map(|row| matrix.row(row));
        let edges = [
            forward + across,
            forward - across,
            forward + up,
            forward - up,
        ];
        let voxel = camera.at.voxel;
        Self {
            voxel: [voxel.x(), voxel.y(), voxel.z()],
            offset: camera.at.offset,
            normals: edges.map(Vec4::truncate),
        }
    }

    fn origin(&self, chunk: ChunkPos) -> [i32; 3] {
        let [x, y, z] = self.voxel;
        [
            (chunk.x() * CHUNK_SIZE - x) as i32,
            (chunk.y() * CHUNK_SIZE - y) as i32,
            (chunk.z() * CHUNK_SIZE - z) as i32,
        ]
    }

    /// The lowest and highest corner of a chunk, relative to the camera itself.
    fn corners(&self, origin: [i32; 3]) -> (Vec3, Vec3) {
        let low = Vec3::from(origin.map(|n| n as f32)) - self.offset;
        (low, low + CHUNK_SIZE as f32)
    }

    /// Whether some of the chunk may be in the picture.
    fn sees(&self, origin: [i32; 3]) -> bool {
        let (low, high) = self.corners(origin);
        // The corner that is furthest in the direction of the normal decides.
        let inside = |normal: &Vec3| (*normal * low).max(*normal * high).element_sum() >= 0.0;
        self.normals.iter().all(inside)
    }

    /// Whether the camera may be in front of some sides of the chunk that face this way.
    fn faces(&self, origin: [i32; 3], face: Face) -> bool {
        let (low, high) = self.corners(origin);
        let side = face as usize;
        match side % 2 {
            0 => high[side / 2] > 0.0,
            _ => low[side / 2] < 0.0,
        }
    }
}
