//! Cuts as bytes. All numbers have their lowest byte first.
//!
//! | bytes | content |
//! |---|---|
//! | 8 | `VOLCUTS` and a zero |
//! | 4 | version, 1 |
//! | 3 x 4 | columns, rows, slices |
//! | 8 | hash of the values of all voxels |
//! | 8 | how many voxels are hidden |
//! | 8 | 0: runs follow; n > 0: words follow, the first one is number n - 1 |
//! | any | the hidden voxels, see `packed.rs` |
//! | 8 | hash of all bytes before |
//!
//! The hashes find mistakes and damage. They are no protection against intent.

use crate::bits::{Grid, zeros};
use crate::packed::Packed;
use crate::work::{Callback, Stage, each_part};
use crate::{EditError, VolumeEdit};
use viewer_types::Volume;

const NAME: [u8; 8] = *b"VOLCUTS\0";
const VERSION: u32 = 1;
const HEAD: usize = 8 + 4 + 12 + 8 + 8 + 8;

fn mix(hash: u64, value: u64) -> u64 {
    let n = (hash ^ value).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    n ^ n >> 32
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    bytes.chunks(8).fold(bytes.len() as u64, |hash, part| {
        let mut word = [0; 8];
        word[..part.len()].copy_from_slice(part);
        mix(hash, u64::from_le_bytes(word))
    })
}

/// Of every slice by itself, and then of these.
fn hash_volume(volume: &Volume, progress: Callback<'_>) -> Result<u64, EditError> {
    let [width, height, depth] = volume.dims.map(|n| n as usize);
    let mut slices = zeros::<u64>(depth)?;
    let count = volume.voxels.len() as u64;
    each_part(
        &mut slices,
        1,
        count,
        Stage::Comparing,
        progress,
        |z, out| {
            let values = &volume.voxels[z * width * height..(z + 1) * width * height];
            let hash = values.chunks(2).fold(0, |hash, pair| {
                let bits = |i: usize| pair.get(i).map_or(0, |v| u64::from(v.to_bits()));
                mix(hash, bits(0) | bits(1) << 32)
            });
            out.fill(hash);
        },
    )?;
    Ok(slices.into_iter().fold(0, mix))
}

impl VolumeEdit {
    /// What is hidden, to keep it in a file: mostly about a megabyte. The steps to undo are not
    /// kept.
    pub fn save(&self, volume: &Volume, progress: Callback<'_>) -> Result<Vec<u8>, EditError> {
        self.expect(volume)?;
        let hash = hash_volume(volume, progress)?;
        let hidden = self.restore_all()?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(HEAD + hidden.bits.bytes() as usize + 8)
            .map_err(|_| EditError::OutOfMemory)?;
        bytes.extend(NAME);
        bytes.extend(VERSION.to_le_bytes());
        volume
            .dims
            .iter()
            .for_each(|n| bytes.extend(n.to_le_bytes()));
        bytes.extend(hash.to_le_bytes());
        bytes.extend(hidden.voxels().to_le_bytes());
        match &hidden.bits {
            Packed::Runs(runs) => {
                bytes.extend(0u64.to_le_bytes());
                bytes.extend(runs);
            }
            Packed::Words { first, words } => {
                bytes.extend((*first as u64 + 1).to_le_bytes());
                words.iter().for_each(|w| bytes.extend(w.to_le_bytes()));
            }
        }
        let end = hash_bytes(&bytes);
        bytes.extend(end.to_le_bytes());
        Ok(bytes)
    }

    /// No file with cuts for a volume of this size is larger. Do not read more than that.
    /// `None` if there cannot be such a volume.
    pub fn largest_save(dims: [u32; 3]) -> Option<u64> {
        let words = Grid::new(dims)?.words as u64;
        words.checked_mul(8)?.checked_add(HEAD as u64 + 8)
    }

    /// The state that was saved, without steps to undo. Any bytes can be given. The volume must
    /// have the same values at the same voxels; its position does not matter.
    pub fn load(
        volume: &Volume,
        undo_bytes: u64,
        bytes: &[u8],
        progress: Callback<'_>,
    ) -> Result<Self, EditError> {
        let mut edit = Self::new(volume, undo_bytes)?;
        let mut rest = bytes;
        if take(&mut rest)? != NAME {
            return Err(EditError::Damaged);
        }
        // Later versions may have another order from here on.
        let version = u32::from_le_bytes(take(&mut rest)?);
        if version > VERSION {
            return Err(EditError::NewerVersion(version));
        }
        let largest = Self::largest_save(volume.dims).ok_or(EditError::InvalidVolume)?;
        let (all, end) = bytes.split_last_chunk::<8>().ok_or(EditError::Damaged)?;
        if version == 0 || hash_bytes(all) != u64::from_le_bytes(*end) {
            return Err(EditError::Damaged);
        }
        for n in volume.dims {
            if u32::from_le_bytes(take(&mut rest)?) != n {
                return Err(EditError::OtherVolume);
            }
        }
        if bytes.len() as u64 > largest {
            return Err(EditError::Damaged);
        }
        let mut number = || take(&mut rest).map(u64::from_le_bytes);
        let (hash, hidden, first) = (number()?, number()?, number()?);
        let content = all.get(HEAD..).ok_or(EditError::Damaged)?;
        // Before the values, which take longest.
        let packed = match usize::try_from(first).map_err(|_| EditError::Damaged)? {
            0 => Packed::runs_from(content)?,
            first => Packed::words_from(first - 1, content)?,
        };
        if !packed.flip(&mut edit.shown) {
            return Err(EditError::Damaged);
        }
        // Bits after the last column are 0, so a wrong one is now 1.
        let grid = edit.grid;
        let ends = edit.shown.iter().skip(grid.row_words - 1);
        let outside = ends.step_by(grid.row_words).any(|w| w & !grid.last != 0);
        let shown: u64 = edit.shown.iter().map(|w| u64::from(w.count_ones())).sum();
        edit.hidden = (volume.voxels.len() as u64).saturating_sub(shown);
        if outside || edit.hidden != hidden {
            return Err(EditError::Damaged);
        }
        if hash_volume(volume, progress)? != hash {
            return Err(EditError::OtherVolume);
        }
        Ok(edit)
    }
}

fn take<const N: usize>(bytes: &mut &[u8]) -> Result<[u8; N], EditError> {
    let (first, rest) = bytes.split_first_chunk::<N>().ok_or(EditError::Damaged)?;
    *bytes = rest;
    Ok(*first)
}
