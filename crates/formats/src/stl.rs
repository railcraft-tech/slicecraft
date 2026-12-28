//! STL, binary and ASCII.

use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};

use anyhow::{bail, Context, Result};
use slicecraft_domain::geometry::{cross, sub, Bounds};
use slicecraft_domain::mesh::{Mesh, MeshBuilder};

/// Read an STL. Binary is told from ASCII by its size, because some binary
/// files start with the word `solid` too.
pub fn read<R: Read + Seek>(mut input: R) -> Result<Mesh> {
    match kind(&mut input)? {
        Some(count) => read_binary(BufReader::with_capacity(1 << 20, input), count),
        None => read_ascii(BufReader::with_capacity(1 << 20, input)),
    }
}

/// Which kind of STL `input` is: its triangle count when binary, `None`
/// when ASCII.
pub fn binary_count<R: Read + Seek>(input: &mut R) -> Result<Option<u32>> {
    kind(input)
}

fn kind<R: Read + Seek>(input: &mut R) -> Result<Option<u32>> {
    let len = input.seek(SeekFrom::End(0))?;
    input.seek(SeekFrom::Start(0))?;
    let mut head = [0u8; 84];
    let got = read_up_to(input, &mut head)?;
    input.seek(SeekFrom::Start(0))?;
    if got == 84 {
        let count = u32::from_le_bytes(head[80..84].try_into().unwrap());
        if 84 + 50 * u64::from(count) == len {
            return Ok(Some(count));
        }
    }
    // Text has no zero bytes; a binary header that starts with `solid` has
    // them after its name, or in its triangle count.
    if head.starts_with(b"solid") && !head[..got].contains(&0) {
        return Ok(None);
    }
    if got < 84 {
        bail!("not an STL: {len} bytes, and no ASCII 'solid' header");
    }
    let count = u32::from_le_bytes(head[80..84].try_into().unwrap());
    bail!(
        "not a whole binary STL: its header says {count} triangles, which take {} bytes, and the file has {len}; it may be a broken download",
        84 + 50 * u64::from(count)
    )
}

/// Records per chunk the workers take: 4 MB.
const RECORDS: usize = 80_000;

/// The box around every corner, and the triangle count, without building a
/// mesh: binary files are read in chunks that workers measure in parallel.
pub fn bounds<R: Read + Seek>(mut input: R) -> Result<(Bounds, usize)> {
    let Some(count) = kind(&mut input)? else {
        return ascii_bounds(BufReader::with_capacity(1 << 20, input));
    };
    if count == 0 {
        bail!("the STL has no triangles");
    }
    let mut input = BufReader::with_capacity(1 << 20, input);
    input.seek(SeekFrom::Start(84))?;
    let mut left = count as usize;
    let mut first = 0usize;
    let mut out = Bounds::EMPTY;
    slicecraft_application::parallel::ordered(
        slicecraft_application::parallel::threads(),
        || {
            if left == 0 {
                return Ok(None);
            }
            let n = left.min(RECORDS);
            let mut bytes = vec![0u8; n * 50];
            input
                .read_exact(&mut bytes)
                .with_context(|| format!("triangles {first}..{}", first + n))?;
            let at = first;
            first += n;
            left -= n;
            Ok(Some((at, bytes)))
        },
        |(at, bytes): (usize, Vec<u8>)| record_bounds(&bytes, at),
        |b: Bounds| {
            out = out.union(&b);
            Ok(())
        },
    )?;
    Ok((out, count as usize))
}

/// Copy a binary STL through `t`, record by record, without building a
/// mesh: workers turn chunks of records, the calling thread writes them in
/// order. Normals are worked out again from the new corners, and a
/// mirroring `t` reverses each triangle so it still faces outward. The
/// header and attribute bytes stay. Returns the triangle count.
pub fn transform_copy<R: Read + Seek, W: Write>(
    mut input: R,
    out: W,
    t: &slicecraft_domain::geometry::Transform,
) -> Result<usize> {
    let Some(count) = kind(&mut input)? else {
        bail!("an ASCII STL is copied through a mesh, not record by record");
    };
    let mut input = BufReader::with_capacity(1 << 20, input);
    let mut out = std::io::BufWriter::with_capacity(1 << 20, out);
    let mut head = [0u8; 84];
    input.read_exact(&mut head)?;
    out.write_all(&head)?;
    let mirror = t.determinant() < 0.0;
    let mut left = count as usize;
    let mut first = 0usize;
    slicecraft_application::parallel::ordered(
        slicecraft_application::parallel::threads(),
        || {
            if left == 0 {
                return Ok(None);
            }
            let n = left.min(RECORDS);
            let mut bytes = vec![0u8; n * 50];
            input
                .read_exact(&mut bytes)
                .with_context(|| format!("triangles {first}..{}", first + n))?;
            first += n;
            left -= n;
            Ok(Some(bytes))
        },
        |mut bytes: Vec<u8>| {
            for record in bytes.chunks_exact_mut(50) {
                turn_record(record, t, mirror);
            }
            Ok(bytes)
        },
        |bytes: Vec<u8>| Ok(out.write_all(&bytes)?),
    )?;
    out.flush()?;
    Ok(count as usize)
}

/// One record through `t`: corners moved, the normal worked out again.
fn turn_record(record: &mut [u8], t: &slicecraft_domain::geometry::Transform, mirror: bool) {
    let get = |r: &[u8], at: usize| f32::from_le_bytes(r[at..at + 4].try_into().unwrap());
    let mut p = [[0f64; 3]; 3];
    for (k, corner) in p.iter_mut().enumerate() {
        let at = 12 + k * 12;
        *corner = t.apply([
            f64::from(get(record, at)),
            f64::from(get(record, at + 4)),
            f64::from(get(record, at + 8)),
        ]);
    }
    if mirror {
        p.swap(1, 2);
    }
    let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
    let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    let n = if l > 0.0 { n.map(|v| v / l) } else { [0.0; 3] };
    for (k, v) in [n].iter().chain(&p).enumerate() {
        for (axis, c) in v.iter().enumerate() {
            let at = k * 12 + axis * 4;
            record[at..at + 4].copy_from_slice(&(*c as f32).to_le_bytes());
        }
    }
}

/// The box around the corners of whole 50-byte records; `first` numbers
/// the first record for errors.
fn record_bounds(bytes: &[u8], first: usize) -> Result<Bounds> {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for (n, record) in bytes.chunks_exact(50).enumerate() {
        for k in 0..3 {
            for (axis, (l, h)) in lo.iter_mut().zip(hi.iter_mut()).enumerate() {
                let at = 12 + k * 12 + axis * 4;
                let v = f32::from_le_bytes(record[at..at + 4].try_into().unwrap());
                if !v.is_finite() {
                    bail!(
                        "triangle {} has a coordinate that is not a number",
                        first + n
                    );
                }
                *l = l.min(v);
                *h = h.max(v);
            }
        }
    }
    Ok(Bounds {
        min: lo.map(f64::from),
        max: hi.map(f64::from),
    })
}

fn ascii_bounds(input: impl BufRead) -> Result<(Bounds, usize)> {
    let mut out = Bounds::EMPTY;
    let mut corners = 0usize;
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
        out.add(p.map(f64::from));
        corners += 1;
    }
    if corners < 3 {
        bail!("the ASCII STL has no triangles");
    }
    Ok((out, corners / 3))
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
    fn bounds_without_a_mesh_match_the_mesh() {
        let mut cube = Mesh::cuboid([-1.0, 2.0, 3.0], [10.0, 20.0, 30.0]);
        cube.append(&Mesh::cuboid([40.0, 0.0, 0.0], [41.0, 1.0, 1.0]));
        let mut bytes = Vec::new();
        write(&cube, &mut bytes).unwrap();
        let (b, n) = bounds(Cursor::new(&bytes)).unwrap();
        assert_eq!(b, cube.bounds());
        assert_eq!(n, 24);
        let ascii = "solid x\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 -2\nvertex 0 3 0\nendloop\nendfacet\nendsolid x\n";
        let (b, n) = bounds(Cursor::new(ascii.as_bytes())).unwrap();
        assert_eq!((b.min, b.max, n), ([0.0, 0.0, -2.0], [1.0, 3.0, 0.0], 1));
    }

    #[test]
    fn a_copy_through_a_transform_matches_the_mesh_path() {
        use slicecraft_domain::geometry::Transform;
        let cube = Mesh::cuboid([-1.0, 2.0, 3.0], [10.0, 20.0, 30.0]);
        let mut bytes = Vec::new();
        write(&cube, &mut bytes).unwrap();
        for t in [
            Transform::scale_about([4.5, 11.0, 3.0], [1.5; 3]),
            Transform::scale([-1.0, 1.0, 2.0]),
        ] {
            let mut out = Vec::new();
            assert_eq!(
                transform_copy(Cursor::new(&bytes), &mut out, &t).unwrap(),
                12
            );
            assert_eq!(out.len(), bytes.len());
            let streamed = read(Cursor::new(&out)).unwrap();
            let mut expected = cube.clone();
            expected.transform(&t);
            assert_eq!(streamed.bounds(), expected.bounds());
            assert!(
                (streamed.signed_volume() - expected.signed_volume()).abs() < 1e-3,
                "faces stay outward"
            );
            assert!(streamed.signed_volume() > 0.0);
        }
    }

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
