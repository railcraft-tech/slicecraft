//! STL, binary and ASCII.

use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};

use anyhow::{bail, Context, Result};
use slicecraft_domain::geometry::{cross, sub};
use slicecraft_domain::mesh::{Mesh, MeshBuilder};

/// Read an STL. Binary is told from ASCII by its size, because some binary
/// files start with the word `solid` too.
pub fn read<R: Read + Seek>(mut input: R) -> Result<Mesh> {
    let len = input.seek(SeekFrom::End(0))?;
    input.seek(SeekFrom::Start(0))?;
    let mut head = [0u8; 84];
    let got = read_up_to(&mut input, &mut head)?;
    input.seek(SeekFrom::Start(0))?;
    if got == 84 {
        let count = u32::from_le_bytes(head[80..84].try_into().unwrap());
        if 84 + 50 * u64::from(count) == len {
            return read_binary(BufReader::with_capacity(1 << 20, input), count);
        }
    }
    if head.starts_with(b"solid") {
        return read_ascii(BufReader::with_capacity(1 << 20, input));
    }
    bail!("not an STL: neither the binary size nor an ASCII 'solid' header matches")
}

fn read_up_to(input: &mut impl Read, buf: &mut [u8]) -> Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        let k = input.read(&mut buf[n..])?;
        if k == 0 {
            break;
        }
        n += k;
    }
    Ok(n)
}

fn read_binary(mut input: impl Read, count: u32) -> Result<Mesh> {
    let mut skip = [0u8; 84];
    input.read_exact(&mut skip)?;
    let mut builder = MeshBuilder::with_capacity(count as usize);
    let mut record = [0u8; 50];
    let f = |b: &[u8], i: usize| f32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    for n in 0..count {
        input
            .read_exact(&mut record)
            .with_context(|| format!("triangle {n} of {count}"))?;
        let corner = |k: usize| {
            [
                f(&record, 12 + k * 12),
                f(&record, 16 + k * 12),
                f(&record, 20 + k * 12),
            ]
        };
        let corners = [corner(0), corner(1), corner(2)];
        if corners.iter().flatten().any(|c| !c.is_finite()) {
            bail!("triangle {n} has a coordinate that is not a number");
        }
        builder.triangle(corners);
    }
    if builder.is_empty() {
        bail!("the STL has no triangles");
    }
    Ok(builder.finish())
}

fn read_ascii(input: impl BufRead) -> Result<Mesh> {
    let mut builder = MeshBuilder::default();
    let mut corners = Vec::with_capacity(3);
    for (n, line) in input.lines().enumerate() {
        let line = line?;
        let mut words = line.split_ascii_whitespace();
        if words.next() != Some("vertex") {
            continue;
        }
        let mut p = [0f32; 3];
        for c in &mut p {
            *c = words
                .next()
                .and_then(|w| w.parse().ok())
                .with_context(|| format!("line {}: bad vertex", n + 1))?;
        }
        if p.iter().any(|c| !c.is_finite()) {
            bail!("line {}: a coordinate is not a number", n + 1);
        }
        corners.push(p);
        if corners.len() == 3 {
            builder.triangle([corners[0], corners[1], corners[2]]);
            corners.clear();
        }
    }
    if builder.is_empty() {
        bail!("the ASCII STL has no triangles");
    }
    Ok(builder.finish())
}

/// Write a binary STL with computed normals.
pub fn write(mesh: &Mesh, out: impl Write) -> Result<()> {
    let mut out = std::io::BufWriter::with_capacity(1 << 20, out);
    let mut header = [0u8; 80];
    let label = b"slicecraft";
    header[..label.len()].copy_from_slice(label);
    out.write_all(&header)?;
    let count = u32::try_from(mesh.triangles.len()).context("too many triangles for STL")?;
    out.write_all(&count.to_le_bytes())?;
    let mut record = [0u8; 50];
    for (t, tri) in mesh.triangles.iter().enumerate() {
        let [a, b, c] = mesh.corners(t);
        let n = cross(sub(b, a), sub(c, a));
        let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        let n = if l > 0.0 { n.map(|v| v / l) } else { [0.0; 3] };
        let values = [n.map(|v| v as f32)]
            .into_iter()
            .chain(tri.iter().map(|&i| mesh.vertices[i as usize]));
        for (k, p) in values.enumerate() {
            for (j, v) in p.iter().enumerate() {
                let at = k * 12 + j * 4;
                record[at..at + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        out.write_all(&record)?;
    }
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn binary_round_trip_welds_vertices() {
        let cube = Mesh::cuboid([0.0; 3], [10.0, 20.0, 30.0]);
        let mut bytes = Vec::new();
        write(&cube, &mut bytes).unwrap();
        assert_eq!(bytes.len(), 84 + 50 * 12);
        let back = read(Cursor::new(bytes)).unwrap();
        assert_eq!(back.vertices.len(), 8);
        assert_eq!(back.triangles.len(), 12);
        assert!((back.signed_volume() - 6000.0).abs() < 1e-3);
    }

    #[test]
    fn ascii_is_read() {
        let text = "solid t\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid t\n";
        let m = read(Cursor::new(text.as_bytes().to_vec())).unwrap();
        assert_eq!(m.triangles.len(), 1);
    }

    #[test]
    fn a_binary_file_that_starts_with_solid_is_binary() {
        let mut bytes = Vec::new();
        write(&Mesh::cuboid([0.0; 3], [1.0; 3]), &mut bytes).unwrap();
        bytes[..5].copy_from_slice(b"solid");
        assert_eq!(read(Cursor::new(bytes)).unwrap().triangles.len(), 12);
    }
}
