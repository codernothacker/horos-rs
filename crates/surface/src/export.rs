use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use viewer_types::{cross, dot};

use crate::{Control, Error, Mesh, sub};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    StlBinary,
    StlAscii,
    Obj,
}

/// Coordinate axes of an exported file. Going from one to the other turns the
/// mesh by 180 degrees about the head axis; nothing is mirrored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Axes {
    /// DICOM: +x left, +y posterior, +z head.
    #[default]
    Lps,
    /// +x right, +y anterior, +z head, as in NIfTI and 3D Slicer.
    Ras,
}

impl Axes {
    fn name(self) -> &'static str {
        match self {
            Self::Lps => "LPS (+x left, +y posterior, +z head)",
            Self::Ras => "RAS (+x right, +y anterior, +z head)",
        }
    }

    fn apply(self, [x, y, z]: [f32; 3]) -> [f32; 3] {
        match self {
            Self::Lps => [x, y, z],
            // Adding zero turns -0 into 0.
            Self::Ras => [-x + 0.0, -y + 0.0, z],
        }
    }
}

impl Mesh {
    /// Writes the mesh in mm to a temporary file in the same folder, then renames
    /// it; an existing file is replaced only on success. The header names the
    /// unit and the axes and nothing else.
    pub fn export(
        &self,
        path: &Path,
        format: Format,
        axes: Axes,
        control: &Control<'_>,
    ) -> Result<(), Error> {
        // Before touching the disk.
        self.check_export()?;
        let (mut temporary, file) = Temporary::create(path)?;
        let mut out = BufWriter::with_capacity(1 << 16, file);
        self.write_to(&mut out, format, axes, control)?;
        let file = out.into_inner().map_err(|e| Error::Io(e.into_error()))?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary.0, path)?;
        temporary.0.clear();
        Ok(())
    }

    fn check_export(&self) -> Result<(), Error> {
        self.validate()?;
        if self.triangles.is_empty() {
            return Err(Error::Empty);
        }
        Ok(())
    }

    /// Like [`Mesh::export`], to any writer. Give it a buffered one.
    pub fn write_to(
        &self,
        out: &mut impl Write,
        format: Format,
        axes: Axes,
        control: &Control<'_>,
    ) -> Result<(), Error> {
        self.check_export()?;
        const BLOCK: usize = 1 << 14;
        let blocks = |len: usize, from: f64, to: f64| {
            move |i: usize| {
                if i.is_multiple_of(BLOCK) {
                    control.step(from + (to - from) * i as f64 / len as f64)
                } else {
                    Ok(())
                }
            }
        };
        let step = blocks(self.triangles.len(), 0.0, 1.0);
        let facet = |t: &[u32; 3]| {
            let p = t.map(|v| axes.apply(self.vertices[v as usize]));
            let [a, b, c] = p.map(|p| p.map(f64::from));
            let n = cross(sub(b, a), sub(c, a));
            let length = dot(n, n).sqrt();
            let n = if length > 0.0 {
                n.map(|c| (c / length) as f32 + 0.0)
            } else {
                [0.0; 3]
            };
            [n, p[0], p[1], p[2]]
        };
        match format {
            Format::StlBinary => {
                // Must not begin with "solid", which marks the text format.
                let mut header = [b' '; 80];
                let text = format!("Mesh, unit mm, axes {}", axes.name());
                for (h, b) in header.iter_mut().zip(text.bytes()) {
                    *h = b;
                }
                out.write_all(&header)?;
                out.write_all(&(self.triangles.len() as u32).to_le_bytes())?;
                for (i, t) in self.triangles.iter().enumerate() {
                    step(i)?;
                    let mut record = [0; 50];
                    let numbers = facet(t).into_iter().flatten();
                    for (bytes, n) in record.as_chunks_mut::<4>().0.iter_mut().zip(numbers) {
                        *bytes = n.to_le_bytes();
                    }
                    out.write_all(&record)?;
                }
            }
            Format::StlAscii => {
                writeln!(out, "solid mesh, unit mm, axes {}", axes.name())?;
                for (i, t) in self.triangles.iter().enumerate() {
                    step(i)?;
                    let [n, a, b, c] = facet(t);
                    writeln!(out, "facet normal {:e} {:e} {:e}", n[0], n[1], n[2])?;
                    writeln!(out, " outer loop")?;
                    for p in [a, b, c] {
                        writeln!(out, "  vertex {:e} {:e} {:e}", p[0], p[1], p[2])?;
                    }
                    writeln!(out, " endloop\nendfacet")?;
                }
                writeln!(out, "endsolid mesh")?;
            }
            Format::Obj => {
                writeln!(out, "# unit mm\n# axes {}\no mesh", axes.name())?;
                let step = blocks(self.vertices.len(), 0.0, 0.5);
                for (i, v) in self.vertices.iter().enumerate() {
                    step(i)?;
                    let [x, y, z] = axes.apply(*v);
                    writeln!(out, "v {x} {y} {z}")?;
                }
                let step = blocks(self.triangles.len(), 0.5, 1.0);
                for (i, t) in self.triangles.iter().enumerate() {
                    step(i)?;
                    writeln!(out, "f {} {} {}", t[0] + 1, t[1] + 1, t[2] + 1)?;
                }
            }
        }
        out.flush()?;
        control.step(1.0)
    }
}

/// Deleted when dropped, unless the path was cleared.
struct Temporary(PathBuf);

impl Temporary {
    fn create(target: &Path) -> Result<(Self, File), Error> {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        loop {
            let n = COUNT.fetch_add(1, Ordering::Relaxed);
            let name = format!(".mesh-{}-{n}.tmp", std::process::id());
            let path = target.with_file_name(name);
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => return Ok((Self(path), file)),
                // Left over from another process with the same number.
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.0);
        }
    }
}
