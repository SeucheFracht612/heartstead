//! Compact storage for a cube of values.

use std::{slice, sync::Arc};

use crate::encode::{BadData, Reader, Value};

/// `CELLS` values, stored as compactly as their variety allows.
///
/// - One value: only that value, without any allocation.
/// - Up to 256 different values: a palette, and an index of 1, 2, 4, or 8 bits per cell.
/// - More: a plain array.
///
/// Copies share memory until one of them is changed. Changing a cell may widen the storage, but
/// never narrows it, so alternating edits cannot cause repeated conversions. [`Self::compact`]
/// narrows it.
#[derive(Debug, Clone)]
pub(crate) struct PackedGrid<V, const CELLS: usize> {
    cells: Cells<V, CELLS>,
}

#[derive(Debug, Clone)]
enum Cells<V, const CELLS: usize> {
    Uniform(V),
    Packed(Arc<Packed<V>>),
    Plain(Arc<[V; CELLS]>),
}

#[derive(Debug, Clone)]
struct Packed<V> {
    /// Bits per index: 1, 2, 4, or 8, so an index never crosses from one word into the next.
    width: u32,
    values: Vec<V>,
    /// How many cells use each value. Knowing this makes it cheap to reuse an entry.
    uses: Vec<u16>,
    /// How many entries no cell uses.
    unused: usize,
    words: Box<[u64]>,
}

const MAX_PALETTE: usize = 256;

fn width_for(values: usize) -> u32 {
    match values {
        0..=2 => 1,
        3..=4 => 2,
        5..=16 => 4,
        _ => 8,
    }
}

impl<V: Copy + Eq> Packed<V> {
    fn slot(&self, index: usize) -> usize {
        let bit = index * self.width as usize;
        (self.words[bit / 64] >> (bit % 64)) as usize & ((1 << self.width) - 1)
    }

    /// The palette entry that cell `index` can use for `value`, or `None` if there is no room.
    fn slot_for(&self, index: usize, value: V) -> Option<usize> {
        if let Some(slot) = self.values.iter().position(|v| *v == value) {
            return Some(slot);
        }
        let current = self.slot(index);
        if self.uses[current] == 1 {
            return Some(current); // This edit frees it.
        }
        if self.unused > 0 {
            return self.uses.iter().position(|uses| *uses == 0);
        }
        let next = self.values.len();
        (next < 1 << self.width).then_some(next)
    }

    fn assign(&mut self, index: usize, slot: usize, value: V) {
        let old = self.slot(index);
        self.uses[old] -= 1;
        self.unused += usize::from(self.uses[old] == 0);
        if slot == self.values.len() {
            self.values.push(value);
            self.uses.push(0);
            self.unused += 1;
        }
        self.values[slot] = value;
        self.unused -= usize::from(self.uses[slot] == 0);
        self.uses[slot] += 1;
        self.put(index, slot);
    }

    fn put(&mut self, index: usize, slot: usize) {
        let bit = index * self.width as usize;
        let mask = (1 << self.width) - 1;
        let word = &mut self.words[bit / 64];
        *word = *word & !(mask << (bit % 64)) | (slot as u64) << (bit % 64);
    }

    /// The same content with twice as many bits per index. Not for the widest palette.
    fn widened(&self) -> Self {
        let words = self
            .words
            .iter()
            .flat_map(|word| [word & u64::from(u32::MAX), word >> 32])
            .map(|half| spread(half, self.width))
            .collect();
        Self {
            width: self.width * 2,
            values: self.values.clone(),
            uses: self.uses.clone(),
            unused: self.unused,
            words,
        }
    }

    fn read(&self, out: &mut [V]) {
        let mask = (1 << self.width) - 1;
        let per_word = (64 / self.width) as usize;
        for (cells, word) in out.chunks_exact_mut(per_word).zip(&self.words) {
            let mut word = *word;
            for cell in cells {
                *cell = self.values[(word & mask) as usize];
                word >>= self.width;
            }
        }
    }
}

/// Puts numbers of `WIDTH` bits next to each other.
fn pack<const WIDTH: u32>(slots: &[u8]) -> Box<[u64]> {
    let eights = slots.as_chunks::<8>().0;
    let words = eights.chunks_exact(8 / WIDTH as usize).map(|eights| {
        let parts = eights.iter().zip((0..).step_by(8 * WIDTH as usize));
        parts.fold(0, |word, (slots, shift)| {
            let mut fields = u64::from_le_bytes(*slots);
            // Eight numbers with zeros in between, then four of twice the size, and so on.
            if WIDTH < 8 {
                fields = (fields | fields >> (8 - WIDTH)) & ones(2 * WIDTH, 16);
                fields = (fields | fields >> (16 - 2 * WIDTH)) & ones(4 * WIDTH, 32);
                fields = (fields | fields >> (32 - 4 * WIDTH)) & ones(8 * WIDTH, 64);
            }
            word | fields << shift
        })
    });
    words.collect()
}

/// This many ones at the lower end of every `period` bits.
const fn ones(count: u32, period: u32) -> u64 {
    if period == 64 {
        return (1 << count) - 1;
    }
    let half = ones(count, 2 * period);
    half | half << period
}

/// Moves the fields of `width` bits in the lower half of a word apart, to twice their distance.
fn spread(half: u64, width: u32) -> u64 {
    let mut fields = half;
    let mut shift = 16;
    while shift >= width {
        // `shift` ones, `shift` zeros, and so on.
        let mask = u64::MAX / ((1 << shift) + 1);
        fields = (fields | fields << shift) & mask;
        shift /= 2;
    }
    fields
}

impl<V: Copy + Eq, const CELLS: usize> PackedGrid<V, CELLS> {
    /// Words hold whole numbers of cells, and a `u16` can count all of them.
    const FITS: () = assert!(CELLS.is_multiple_of(64) && CELLS <= u16::MAX as usize);

    pub fn uniform(value: V) -> Self {
        let () = Self::FITS;
        Self {
            cells: Cells::Uniform(value),
        }
    }

    /// Stores `cells` as compactly as possible.
    ///
    /// # Panics
    /// If there are not exactly `CELLS` of them.
    pub fn from_cells(cells: &[V]) -> Self {
        let () = Self::FITS;
        assert_eq!(cells.len(), CELLS);
        let mut value = cells[0];
        let mut values = vec![value];
        let mut uses = vec![0];
        let mut slots = vec![0u8; CELLS];
        let (mut slot, mut since) = (0, 0);
        for (index, (cell, stored)) in cells.iter().zip(&mut slots).enumerate() {
            // Most cells equal the one before, so whole runs of them are counted at once.
            if *cell != value {
                uses[slot] += (index - since) as u16;
                (value, since) = (*cell, index);
                slot = match values.iter().position(|v| *v == value) {
                    Some(slot) => slot,
                    None if values.len() == MAX_PALETTE => {
                        return Self {
                            cells: Self::plain(cells),
                        };
                    }
                    None => {
                        values.push(value);
                        uses.push(0);
                        values.len() - 1
                    }
                };
            }
            *stored = slot as u8;
        }
        uses[slot] += (CELLS - since) as u16;
        if let [value] = values[..] {
            return Self::uniform(value);
        }
        let width = width_for(values.len());
        let words = match width {
            1 => pack::<1>(&slots),
            2 => pack::<2>(&slots),
            4 => pack::<4>(&slots),
            _ => pack::<8>(&slots),
        };
        Self {
            cells: Cells::Packed(Arc::new(Packed {
                width,
                values,
                uses,
                unused: 0,
                words,
            })),
        }
    }

    fn plain(cells: &[V]) -> Cells<V, CELLS> {
        let shared: Arc<[V]> = cells.into();
        match shared.try_into() {
            Ok(cells) => Cells::Plain(cells),
            Err(_) => unreachable!("the length was checked"),
        }
    }

    pub fn get(&self, index: usize) -> V {
        match &self.cells {
            Cells::Uniform(value) => *value,
            Cells::Packed(packed) => packed.values[packed.slot(index)],
            Cells::Plain(cells) => cells[index],
        }
    }

    /// Changes one cell and returns its previous value.
    pub fn set(&mut self, index: usize, value: V) -> V {
        assert!(index < CELLS);
        let old = self.get(index);
        if old == value {
            return old;
        }
        match &mut self.cells {
            Cells::Uniform(_) => {
                let mut packed = Packed {
                    width: 1,
                    values: vec![old, value],
                    uses: vec![(CELLS - 1) as u16, 1],
                    unused: 0,
                    words: vec![0; CELLS / 64].into(),
                };
                packed.put(index, 1);
                self.cells = Cells::Packed(Arc::new(packed));
            }
            Cells::Packed(packed) => match packed.slot_for(index, value) {
                Some(slot) => Arc::make_mut(packed).assign(index, slot, value),
                None => {
                    self.cells = if packed.width == 8 {
                        let mut cells = vec![value; CELLS];
                        packed.read(&mut cells);
                        Self::plain(&cells)
                    } else {
                        Cells::Packed(Arc::new(packed.widened()))
                    };
                    self.set(index, value);
                }
            },
            Cells::Plain(cells) => Arc::make_mut(cells)[index] = value,
        }
        old
    }

    /// Writes all cells to `out`, which must have room for exactly that many.
    pub fn read(&self, out: &mut [V]) {
        assert_eq!(out.len(), CELLS);
        match &self.cells {
            Cells::Uniform(value) => out.fill(*value),
            Cells::Packed(packed) => packed.read(out),
            Cells::Plain(cells) => out.copy_from_slice(&cells[..]),
        }
    }

    /// Every value that some cell has. May repeat values, and list some that no cell has any more.
    pub fn values(&self) -> &[V] {
        match &self.cells {
            Cells::Uniform(value) => slice::from_ref(value),
            Cells::Packed(packed) => &packed.values,
            Cells::Plain(cells) => &cells[..],
        }
    }

    /// The value of all cells, if they are all the same.
    pub fn uniform_value(&self) -> Option<V> {
        match &self.cells {
            Cells::Uniform(value) => Some(*value),
            Cells::Packed(packed) => {
                let in_use = packed.values.len() - packed.unused;
                let slot = packed.uses.iter().position(|uses| *uses > 0)?;
                (in_use == 1).then(|| packed.values[slot])
            }
            Cells::Plain(cells) => {
                let first = cells[0];
                cells.iter().all(|value| *value == first).then_some(first)
            }
        }
    }

    /// Uses the narrowest storage again. Takes a while, so it belongs in the background.
    pub fn compact(&mut self) {
        let tight = match &self.cells {
            Cells::Uniform(_) => true,
            Cells::Packed(packed) => {
                packed.unused == 0 && packed.width == width_for(packed.values.len())
            }
            Cells::Plain(_) => false,
        };
        if tight {
            return;
        }
        let mut cells = vec![self.get(0); CELLS];
        self.read(&mut cells);
        let compact = Self::from_cells(&cells);
        // A plain array that has to stay one also stays shared.
        if !matches!(compact.cells, Cells::Plain(_)) {
            *self = compact;
        }
    }

    /// Identifies the memory in use, so that sharing can be recognised.
    pub fn address(&self) -> Option<usize> {
        match &self.cells {
            Cells::Uniform(_) => None,
            Cells::Packed(packed) => Some(Arc::as_ptr(packed).addr()),
            Cells::Plain(cells) => Some(Arc::as_ptr(cells).addr()),
        }
    }

    /// Bytes on the heap, whether they are shared or not.
    pub fn memory(&self) -> usize {
        match &self.cells {
            Cells::Uniform(_) => 0,
            Cells::Packed(packed) => {
                size_of_val(&packed.words[..])
                    + size_of_val(&packed.values[..])
                    + size_of_val(&packed.uses[..])
            }
            Cells::Plain(cells) => size_of_val(&cells[..]),
        }
    }
}

/// The kinds of storage in bytes. A palette is marked by the bits per index.
const UNIFORM: u8 = 0;
const ARRAY: u8 = 16;

impl<V: Value, const CELLS: usize> PackedGrid<V, CELLS> {
    /// Writes the content the way it is stored.
    pub fn to_bytes(&self, out: &mut Vec<u8>) {
        match &self.cells {
            Cells::Uniform(value) => {
                out.push(UNIFORM);
                value.write(out);
            }
            Cells::Packed(packed) => {
                out.push(packed.width as u8);
                out.extend((packed.values.len() as u16).to_le_bytes());
                packed.values.iter().for_each(|value| value.write(out));
                let words = packed.words.iter();
                words.for_each(|word| out.extend(word.to_le_bytes()));
            }
            Cells::Plain(cells) => {
                out.push(ARRAY);
                cells.iter().for_each(|value| value.write(out));
            }
        }
    }

    pub fn from_bytes(reader: &mut Reader) -> Result<Self, BadData> {
        let () = Self::FITS;
        let cells = match reader.byte()? {
            UNIFORM => Cells::Uniform(V::read(reader)?),
            width @ (1 | 2 | 4 | 8) => Cells::Packed(Arc::new(Packed::from_bytes(
                u32::from(width),
                CELLS,
                reader,
            )?)),
            ARRAY => {
                // Looking at the length first avoids reserving memory for nothing.
                let mut reader = Reader::new(reader.take(CELLS * V::BYTES)?);
                let cells = (0..CELLS).map(|_| V::read(&mut reader));
                Self::plain(&cells.collect::<Result<Vec<_>, _>>()?)
            }
            _ => return Err(BadData("unknown kind of storage")),
        };
        Ok(Self { cells })
    }
}

impl<V: Value> Packed<V> {
    fn from_bytes(width: u32, cells: usize, reader: &mut Reader) -> Result<Self, BadData> {
        let count = usize::from(reader.number()?);
        if count == 0 {
            return Err(BadData("too few palette entries"));
        }
        if count > 1 << width {
            return Err(BadData("too many palette entries"));
        }
        let values = (0..count).map(|_| V::read(reader));
        let values: Vec<_> = values.collect::<Result<_, _>>()?;
        let mut sorted = values.clone();
        sorted.sort_unstable();
        if sorted.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(BadData("a palette entry is repeated"));
        }

        let words = reader.take(cells * width as usize / 8)?;
        let (words, _) = words.as_chunks::<8>();
        let words: Box<[u64]> = words.iter().map(|word| u64::from_le_bytes(*word)).collect();
        let mut uses = [0u16; MAX_PALETTE];
        let mask = (1 << width) - 1;
        for word in &words {
            let mut word = *word;
            for _ in 0..64 / width {
                uses[(word & mask) as usize] += 1;
                word >>= width;
            }
        }
        let (uses, outside) = uses.split_at(count);
        if outside.iter().any(|uses| *uses > 0) {
            return Err(BadData("an index points outside the palette"));
        }
        Ok(Self {
            width,
            values,
            uses: uses.to_vec(),
            unused: uses.iter().filter(|uses| **uses == 0).count(),
            words,
        })
    }
}

impl<V: Copy + Eq, const CELLS: usize> PartialEq for PackedGrid<V, CELLS> {
    /// Compares the content, not how it is stored.
    fn eq(&self, other: &Self) -> bool {
        match (&self.cells, &other.cells) {
            (Cells::Uniform(value), _) => other.uniform_value() == Some(*value),
            (_, Cells::Uniform(value)) => self.uniform_value() == Some(*value),
            (Cells::Packed(one), Cells::Packed(two))
                if one.width == two.width && one.values == two.values =>
            {
                // No value is in a palette twice, so equal cells have equal indices.
                Arc::ptr_eq(one, two) || one.words == two.words
            }
            (Cells::Plain(one), Cells::Plain(two)) => Arc::ptr_eq(one, two) || one == two,
            _ => (0..CELLS).all(|index| self.get(index) == other.get(index)),
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::material::MaterialId;

    /// Small, so that many cases run quickly, but large enough for more than 256 values.
    const CELLS: usize = 1024;
    type Grid = PackedGrid<u16, CELLS>;

    fn contents(grid: &Grid) -> Vec<u16> {
        let mut cells = vec![0; CELLS];
        grid.read(&mut cells);
        for (index, cell) in cells.iter().enumerate() {
            assert_eq!(grid.get(index), *cell, "get and read disagree at {index}");
        }
        cells
    }

    /// Bits per cell: 0 for a uniform grid, 16 for a plain array.
    fn bits(grid: &Grid) -> u32 {
        match &grid.cells {
            Cells::Uniform(_) => 0,
            Cells::Packed(packed) => packed.width,
            Cells::Plain(_) => 16,
        }
    }

    fn share_memory(a: &Grid, b: &Grid) -> bool {
        match (&a.cells, &b.cells) {
            (Cells::Uniform(a), Cells::Uniform(b)) => a == b,
            (Cells::Packed(a), Cells::Packed(b)) => Arc::ptr_eq(a, b),
            (Cells::Plain(a), Cells::Plain(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    /// `count` different values, the rest filled with the first one.
    fn with_values(count: usize) -> Grid {
        let cells: Vec<u16> = (0..CELLS)
            .map(|i| if i < count { i as u16 } else { 0 })
            .collect();
        Grid::from_cells(&cells)
    }

    #[test]
    fn storage_is_as_narrow_as_the_number_of_values_allows() {
        for (count, expected) in [
            (1, 0),
            (2, 1),
            (3, 2),
            (4, 2),
            (5, 4),
            (16, 4),
            (17, 8),
            (256, 8),
            (257, 16),
            (CELLS, 16),
        ] {
            let grid = with_values(count);
            assert_eq!(bits(&grid), expected, "{count} values");
            assert_eq!(
                contents(&grid)[..count],
                (0..count as u16).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn set_returns_what_was_there() {
        let mut grid = Grid::uniform(7);
        assert_eq!(grid.set(3, 9), 7);
        assert_eq!(grid.set(3, 8), 9);
        assert_eq!((grid.get(2), grid.get(3), grid.get(4)), (7, 8, 7));
    }

    #[test]
    fn adding_values_converts_the_storage_five_times() {
        let mut grid = Grid::uniform(0);
        let mut seen = vec![0];
        for index in 0..CELLS {
            grid.set(index, index as u16);
            if *seen.last().unwrap() != bits(&grid) {
                seen.push(bits(&grid));
            }
        }
        assert_eq!(seen, [0, 1, 2, 4, 8, 16]);
        assert_eq!(contents(&grid), (0..CELLS as u16).collect::<Vec<_>>());
    }

    #[test]
    fn a_full_palette_reuses_what_an_edit_frees() {
        for full in [2, 4, 16, 256] {
            let mut grid = with_values(full);
            let mut expected = contents(&grid);
            let before = bits(&grid);
            for step in 0..3000 {
                // Every cell but the first few holds value 0, so each of these is the only use.
                let index = 1 + step % (full - 1);
                let value = 1000 + step as u16;
                grid.set(index, value);
                expected[index] = value;
                assert_eq!(bits(&grid), before, "{full} values, step {step}");
            }
            assert_eq!(contents(&grid), expected);
        }
    }

    #[test]
    fn an_entry_freed_earlier_is_reused_too() {
        let mut grid = with_values(4);
        grid.set(1, 0); // Value 1 is gone, and the edit itself adds nothing new.
        grid.set(500, 77);
        assert_eq!(bits(&grid), 2);
        assert_eq!((grid.get(1), grid.get(2), grid.get(500)), (0, 2, 77));
    }

    #[test]
    fn copies_share_memory_until_one_changes() {
        for count in [2, 300] {
            let mut grid = with_values(count);
            let copy = grid.clone();
            assert!(share_memory(&grid, &copy));
            grid.set(1, grid.get(1));
            assert!(
                share_memory(&grid, &copy),
                "setting the same value copied it"
            );

            let before = contents(&copy);
            grid.set(1, 999);
            assert!(!share_memory(&grid, &copy));
            assert_eq!(contents(&copy), before);
            assert_eq!(grid.get(1), 999);
        }
    }

    #[test]
    fn a_single_value_is_recognised_in_every_kind_of_storage() {
        assert_eq!(Grid::uniform(5).uniform_value(), Some(5));
        for count in [2, 17, 300] {
            let mut grid = with_values(count);
            assert_eq!(grid.uniform_value(), None);
            for index in 0..count {
                grid.set(index, 0);
            }
            assert_eq!(grid.uniform_value(), Some(0), "{count} values before");
            assert_ne!(bits(&grid), 0, "edits must not shrink the storage");
            grid.compact();
            assert_eq!(bits(&grid), 0);
        }
    }

    #[test]
    fn compact_shrinks_and_leaves_tight_storage_alone() {
        let mut grid = with_values(300);
        for index in 3..300 {
            grid.set(index, 0);
        }
        let before = contents(&grid);
        grid.compact();
        assert_eq!((bits(&grid), contents(&grid)), (2, before));

        for count in [1, 2, 16, 300] {
            let mut grid = with_values(count);
            let copy = grid.clone();
            grid.compact();
            assert!(share_memory(&grid, &copy), "{count} values");
        }
    }

    #[test]
    fn memory_is_what_the_cells_need() {
        assert_eq!(Grid::uniform(1).memory(), 0);
        let cells = CELLS / 8;
        assert!((cells..cells + 100).contains(&with_values(2).memory()));
        assert!((8 * cells..8 * cells + 2000).contains(&with_values(256).memory()));
        assert_eq!(with_values(257).memory(), CELLS * 2);
    }

    #[test]
    fn equality_ignores_how_the_cells_are_stored() {
        let mut wide = with_values(300);
        for index in 5..300 {
            wide.set(index, 0);
        }
        assert_eq!(wide, with_values(5));
        assert_ne!(wide, with_values(6));

        // Whoever sends a grid may use more bits than it needs.
        let mut bytes = vec![8, 2, 0, 0, 0, 1, 0];
        bytes.extend((0..CELLS).map(|index| u8::from(index == 1)));
        let sent = PackedGrid::<MaterialId, CELLS>::from_bytes(&mut Reader::new(&bytes));
        let sent = sent.unwrap();
        let mut own = PackedGrid::uniform(MaterialId(0));
        own.set(1, MaterialId(1));
        assert!(sent.memory() > own.memory());
        assert!(sent == own && own == sent);

        // Plain arrays, too, up to the last cell.
        let mut plain = with_values(300);
        assert_eq!(plain, with_values(300));
        plain.set(CELLS - 1, 7);
        assert_ne!(plain, with_values(300));
    }

    #[derive(Debug, Clone)]
    enum Op {
        Set(usize, u16),
        Fill(usize, usize, u16),
        Snapshot,
        Restore,
        Compact,
    }

    /// Edits that use few or many different values.
    fn ops() -> impl Strategy<Value = Vec<Op>> {
        prop_oneof![
            Just(2u16),
            Just(5),
            Just(17),
            Just(256),
            Just(257),
            Just(2000)
        ]
        .prop_flat_map(|values| {
            let op = prop_oneof![
                40 => (0..CELLS, 0..values).prop_map(|(i, v)| Op::Set(i, v)),
                4 => (0..CELLS, 1..CELLS, 0..values).prop_map(|(i, n, v)| Op::Fill(i, n, v)),
                2 => Just(Op::Snapshot),
                1 => Just(Op::Restore),
                1 => Just(Op::Compact),
            ];
            prop::collection::vec(op, 0..1500)
        })
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(100))]
        #[test]
        fn behaves_like_a_plain_array(ops in ops(), other in (0..CELLS, 0..2000u16)) {
            let mut grid = Grid::uniform(0);
            let mut model = vec![0u16; CELLS];
            let mut saved = (grid.clone(), model.clone());
            let mut widest = 0;
            for op in ops {
                match op {
                    Op::Set(index, value) => {
                        let old = std::mem::replace(&mut model[index], value);
                        prop_assert_eq!(grid.set(index, value), old);
                    }
                    Op::Fill(start, length, value) => {
                        for (index, cell) in model.iter_mut().enumerate().skip(start).take(length) {
                            grid.set(index, value);
                            *cell = value;
                        }
                    }
                    Op::Snapshot => {
                        prop_assert_eq!(&contents(&saved.0), &saved.1);
                        saved = (grid.clone(), model.clone());
                    }
                    Op::Restore => {
                        (grid, model) = saved.clone();
                        widest = bits(&grid);
                    }
                    Op::Compact => {
                        grid.compact();
                        widest = bits(&grid);
                    }
                }
                // Only ever wider means at most five conversions.
                prop_assert!(bits(&grid) >= widest);
                widest = bits(&grid);
                let all_same = model.iter().all(|v| *v == model[0]).then_some(model[0]);
                prop_assert_eq!(grid.uniform_value(), all_same);
            }
            prop_assert_eq!(contents(&grid), &model[..]);
            prop_assert_eq!(contents(&saved.0), &saved.1[..]);

            // Two are equal if their content is, however each of them is stored.
            let tight = Grid::from_cells(&model);
            prop_assert!(grid == tight && tight == grid);
            prop_assert_eq!(grid == saved.0, model == saved.1);
            let mut almost = [grid.clone(), tight.clone()];
            let (index, value) = other;
            for almost in &mut almost {
                almost.set(index, value);
                for grid in [&grid, &tight] {
                    prop_assert_eq!(almost == grid, value == model[index]);
                    prop_assert_eq!(grid == almost, value == model[index]);
                }
            }
        }
    }
}
