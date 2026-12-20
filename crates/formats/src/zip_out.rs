//! A small zip writer that takes data already compressed, so big entries
//! can be deflated in parallel pieces (as pigz does) and joined here.
//!
//! Entries are written in order: a local header, the data, and once the
//! data is done the header's CRC and sizes are patched by seeking back. A
//! central directory and the end record follow; zip64 records appear only
//! when a size, an offset, or the entry count needs them.

use std::io::{Seek, SeekFrom, Write};

use anyhow::{bail, Result};
use flate2::{Compress, FlushCompress, Status};

/// How an entry's bytes are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Method {
    Stored,
    /// Deflate at this zlib level, 1 to 9.
    Deflate(u32),
    /// Copied as it is from another zip, with that zip's method code.
    Raw(u16),
}

impl Method {
    fn code(self) -> u16 {
        match self {
            Method::Stored => 0,
            Method::Deflate(_) => 8,
            Method::Raw(code) => code,
        }
    }
}

/// Raw deflate of `input`. A piece that is not `last` ends with a sync flush
/// on a byte boundary, so the next piece's stream can follow it directly;
/// the `last` one ends the stream.
pub(crate) fn deflate(input: &[u8], level: u32, last: bool) -> Result<Vec<u8>> {
    let mut c = Compress::new(flate2::Compression::new(level), false);
    let flush = if last {
        FlushCompress::Finish
    } else {
        FlushCompress::Sync
    };
    let mut out = Vec::with_capacity(input.len() / 3 + 1024);
    loop {
        let consumed = c.total_in() as usize;
        let produced = c.total_out();
        let status = c.compress_vec(&input[consumed..], &mut out, flush)?;
        let all_in = c.total_in() as usize == input.len();
        let stuck = c.total_in() as usize == consumed && c.total_out() == produced;
        match status {
            Status::StreamEnd => break,
            // zlib's rule: a flush is complete when it leaves output room;
            // asked again after one that filled the output exactly, it has
            // nothing to do.
            _ if !last && all_in && (out.len() < out.capacity() || stuck) => break,
            Status::BufError if stuck && out.len() < out.capacity() => {
                bail!("deflate made no progress")
            }
            _ => {}
        }
        if out.len() == out.capacity() {
            out.reserve(out.capacity() / 2 + 1024);
        }
    }
    Ok(out)
}

/// The end of an entry's central directory record.
struct Entry {
    name: String,
    method: u16,
    crc: u32,
    compressed: u64,
    size: u64,
    offset: u64,
    /// The local header carries zip64 sizes, so the central one does too.
    zip64_sizes: bool,
}

/// An entry being streamed: where its header and data start.
struct Open {
    name: String,
    method: u16,
    offset: u64,
    data_start: u64,
    zip64_sizes: bool,
}

pub(crate) struct ZipOut<W: Write + Seek> {
    out: W,
    offset: u64,
    entries: Vec<Entry>,
    open: Option<Open>,
    time: u16,
    date: u16,
    /// Values at or above this need zip64. `u32::MAX` but in tests.
    limit: u64,
}

const LOCAL_SIG: u32 = 0x0403_4b50;
const CENTRAL_SIG: u32 = 0x0201_4b50;
const END_SIG: u32 = 0x0605_4b50;
const ZIP64_END_SIG: u32 = 0x0606_4b50;
const ZIP64_LOCATOR_SIG: u32 = 0x0706_4b50;
/// Unix, zip 4.5.
const MADE_BY: u16 = (3 << 8) | 45;
/// A regular file, rw-r--r--.
const EXTERNAL_ATTRS: u32 = 0o100_644 << 16;

impl<W: Write + Seek> ZipOut<W> {
    /// Entries dated `now`: year, month, day, hour, minute, second.
    pub(crate) fn new(out: W, now: [u32; 6]) -> Self {
        let [y, mo, d, h, mi, s] = now;
        let (time, date) = if (1980..2108).contains(&y) {
            (
                ((h << 11) | (mi << 5) | (s / 2)) as u16,
                (((y - 1980) << 9) | (mo << 5) | d) as u16,
            )
        } else {
            (0, (1 << 5) | 1)
        };
        Self {
            out,
            offset: 0,
            entries: Vec::new(),
            open: None,
            time,
            date,
            limit: u64::from(u32::MAX),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_zip64_limit(mut self, limit: u64) -> Self {
        self.limit = limit;
        self
    }

    fn put(&mut self, bytes: &[u8]) -> Result<()> {
        self.out.write_all(bytes)?;
        self.offset += bytes.len() as u64;
        Ok(())
    }

    /// A whole entry from memory, compressed here.
    pub(crate) fn add(&mut self, name: &str, data: &[u8], method: Method) -> Result<()> {
        let compressed = match method {
            Method::Stored => None,
            Method::Deflate(level) => Some(deflate(data, level, true)?),
            Method::Raw(_) => bail!("zip: {name} is raw data; add it with add_raw"),
        };
        let stored = compressed.as_deref().unwrap_or(data);
        let crc = crc32fast::hash(data);
        let (size, csize) = (data.len() as u64, stored.len() as u64);
        let zip64 = size >= self.limit || csize >= self.limit;
        self.begin_inner(name, method, zip64, crc, csize, size)?;
        self.put(stored)?;
        self.end(crc, size)
    }

    /// An entry copied from another zip as it is stored there: `data` gives
    /// its `csize` stored bytes; `crc` and `size` are of its contents.
    pub(crate) fn add_raw(
        &mut self,
        name: &str,
        method: u16,
        crc: u32,
        size: u64,
        csize: u64,
        data: impl std::io::Read,
    ) -> Result<()> {
        let zip64 = size >= self.limit || csize >= self.limit;
        self.begin_inner(name, Method::Raw(method), zip64, crc, csize, size)?;
        let copied = std::io::copy(&mut data.take(csize), &mut self.out)?;
        self.offset += copied;
        if copied != csize {
            bail!("zip: {name} ended after {copied} of {csize} bytes");
        }
        self.end(crc, size)
    }

    /// Start an entry whose compressed data comes through [`Self::data`].
    /// `bound` is the most compressed or uncompressed bytes it can take.
    pub(crate) fn begin(&mut self, name: &str, method: Method, bound: u64) -> Result<()> {
        self.begin_inner(name, method, bound >= self.limit, 0, 0, 0)
    }

    fn begin_inner(
        &mut self,
        name: &str,
        method: Method,
        zip64: bool,
        crc: u32,
        csize: u64,
        size: u64,
    ) -> Result<()> {
        if self.open.is_some() {
            bail!("zip: {name} started before the last entry ended");
        }
        if name.len() > usize::from(u16::MAX) {
            bail!("zip: the entry name {name} is too long");
        }
        let offset = self.offset;
        let mut h = Vec::with_capacity(30 + name.len() + 20);
        put32(&mut h, LOCAL_SIG);
        put16(&mut h, if zip64 { 45 } else { 20 });
        put16(&mut h, flags(name));
        put16(&mut h, method.code());
        put16(&mut h, self.time);
        put16(&mut h, self.date);
        put32(&mut h, crc);
        if zip64 {
            put32(&mut h, u32::MAX);
            put32(&mut h, u32::MAX);
        } else {
            put32(&mut h, csize as u32);
            put32(&mut h, size as u32);
        }
        put16(&mut h, name.len() as u16);
        put16(&mut h, if zip64 { 20 } else { 0 });
        h.extend_from_slice(name.as_bytes());
        if zip64 {
            put16(&mut h, 1);
            put16(&mut h, 16);
            put64(&mut h, size);
            put64(&mut h, csize);
        }
        self.put(&h)?;
        self.open = Some(Open {
            name: name.to_string(),
            method: method.code(),
            offset,
            data_start: self.offset,
            zip64_sizes: zip64,
        });
        Ok(())
    }

    /// Compressed bytes of the open entry.
    pub(crate) fn data(&mut self, bytes: &[u8]) -> Result<()> {
        self.put(bytes)
    }

    /// End the open entry: `crc` and `size` of its uncompressed bytes.
    pub(crate) fn end(&mut self, crc: u32, size: u64) -> Result<()> {
        let Some(open) = self.open.take() else {
            bail!("zip: no entry to end");
        };
        let compressed = self.offset - open.data_start;
        if !open.zip64_sizes && (compressed >= self.limit || size >= self.limit) {
            bail!(
                "zip: {} grew past 4 GiB, more than its size bound allowed",
                open.name
            );
        }
        // Patch the local header: CRC, then the sizes, in the header or in
        // its zip64 field.
        let mut fix = Vec::with_capacity(12);
        put32(&mut fix, crc);
        self.out.seek(SeekFrom::Start(open.offset + 14))?;
        if open.zip64_sizes {
            self.out.write_all(&fix)?;
            let mut sizes = Vec::with_capacity(16);
            put64(&mut sizes, size);
            put64(&mut sizes, compressed);
            self.out.seek(SeekFrom::Start(
                open.offset + 30 + open.name.len() as u64 + 4,
            ))?;
            self.out.write_all(&sizes)?;
        } else {
            put32(&mut fix, compressed as u32);
            put32(&mut fix, size as u32);
            self.out.write_all(&fix)?;
        }
        self.out.seek(SeekFrom::Start(self.offset))?;
        self.entries.push(Entry {
            name: open.name,
            method: open.method,
            crc,
            compressed,
            size,
            offset: open.offset,
            zip64_sizes: open.zip64_sizes,
        });
        Ok(())
    }

    /// Write the central directory and the end records.
    pub(crate) fn finish(mut self) -> Result<W> {
        if let Some(open) = &self.open {
            bail!("zip: {} was not ended", open.name);
        }
        let start = self.offset;
        let mut cd = Vec::new();
        for e in &self.entries {
            let big_sizes = e.zip64_sizes || e.size >= self.limit || e.compressed >= self.limit;
            let big_offset = e.offset >= self.limit;
            let mut extra = Vec::new();
            if big_sizes {
                put64(&mut extra, e.size);
                put64(&mut extra, e.compressed);
            }
            if big_offset {
                put64(&mut extra, e.offset);
            }
            put32(&mut cd, CENTRAL_SIG);
            put16(&mut cd, MADE_BY);
            put16(&mut cd, if extra.is_empty() { 20 } else { 45 });
            put16(&mut cd, flags(&e.name));
            put16(&mut cd, e.method);
            put16(&mut cd, self.time);
            put16(&mut cd, self.date);
            put32(&mut cd, e.crc);
            put32(
                &mut cd,
                if big_sizes {
                    u32::MAX
                } else {
                    e.compressed as u32
                },
            );
            put32(&mut cd, if big_sizes { u32::MAX } else { e.size as u32 });
            put16(&mut cd, e.name.len() as u16);
            put16(
                &mut cd,
                if extra.is_empty() {
                    0
                } else {
                    extra.len() as u16 + 4
                },
            );
            put16(&mut cd, 0); // comment
            put16(&mut cd, 0); // disk
            put16(&mut cd, 0); // internal attributes
            put32(&mut cd, EXTERNAL_ATTRS);
            put32(
                &mut cd,
                if big_offset {
                    u32::MAX
                } else {
                    e.offset as u32
                },
            );
            cd.extend_from_slice(e.name.as_bytes());
            if !extra.is_empty() {
                put16(&mut cd, 1);
                put16(&mut cd, extra.len() as u16);
                cd.extend_from_slice(&extra);
            }
        }
        self.put(&cd)?;
        let (count, size) = (self.entries.len() as u64, cd.len() as u64);
        let zip64 = count >= u64::from(u16::MAX).min(self.limit)
            || size >= self.limit
            || start >= self.limit;
        let mut end = Vec::new();
        if zip64 {
            let record = self.offset;
            put32(&mut end, ZIP64_END_SIG);
            put64(&mut end, 44);
            put16(&mut end, MADE_BY);
            put16(&mut end, 45);
            put32(&mut end, 0);
            put32(&mut end, 0);
            put64(&mut end, count);
            put64(&mut end, count);
            put64(&mut end, size);
            put64(&mut end, start);
            put32(&mut end, ZIP64_LOCATOR_SIG);
            put32(&mut end, 0);
            put64(&mut end, record);
            put32(&mut end, 1);
        }
        put32(&mut end, END_SIG);
        put16(&mut end, 0);
        put16(&mut end, 0);
        let short_count = if zip64 { u16::MAX } else { count as u16 };
        put16(&mut end, short_count);
        put16(&mut end, short_count);
        put32(&mut end, if zip64 { u32::MAX } else { size as u32 });
        put32(&mut end, if zip64 { u32::MAX } else { start as u32 });
        put16(&mut end, 0);
        self.put(&end)?;
        self.out.flush()?;
        Ok(self.out)
    }
}

/// Bit 11 marks a UTF-8 name.
fn flags(name: &str) -> u16 {
    if name.is_ascii() {
        0
    } else {
        1 << 11
    }
}

fn put16(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_le_bytes());
}

fn put32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}

fn put64(v: &mut Vec<u8>, x: u64) {
    v.extend_from_slice(&x.to_le_bytes());
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Read};

    use super::*;

    fn text(n: usize) -> Vec<u8> {
        (0..n)
            .flat_map(|i| format!("<vertex x=\"{i}\" y=\"{}\"/>\n", i * 7 % 13).into_bytes())
            .collect()
    }

    /// Write three entries, one in deflated pieces, and read them back with
    /// the `zip` crate.
    fn round_trip(limit: u64) -> Vec<u8> {
        let big = text(20_000);
        let mut zip = ZipOut::new(Cursor::new(Vec::new()), [2026, 12, 19, 18, 30, 12])
            .with_zip64_limit(limit);
        zip.add("small.txt", b"hello", Method::Deflate(6)).unwrap();
        zip.add("Metadata/ąę.png", b"\x89PNG raw", Method::Stored)
            .unwrap();
        zip.begin("3D/big.model", Method::Deflate(1), big.len() as u64 * 2)
            .unwrap();
        let pieces: Vec<&[u8]> = big.chunks(10_007).collect();
        let mut crc = crc32fast::Hasher::new();
        for (i, piece) in pieces.iter().enumerate() {
            let mut h = crc32fast::Hasher::new();
            h.update(piece);
            crc.combine(&h);
            zip.data(&deflate(piece, 1, i + 1 == pieces.len()).unwrap())
                .unwrap();
        }
        zip.end(crc.finalize(), big.len() as u64).unwrap();
        zip.add("empty", b"", Method::Deflate(6)).unwrap();
        let bytes = zip.finish().unwrap().into_inner();

        let mut archive = zip::ZipArchive::new(Cursor::new(bytes.clone())).unwrap();
        assert_eq!(archive.len(), 4);
        let mut read = |name: &str| {
            let mut entry = archive.by_name(name).unwrap();
            let mut v = Vec::new();
            entry.read_to_end(&mut v).unwrap();
            v
        };
        assert_eq!(read("small.txt"), b"hello");
        assert_eq!(read("Metadata/ąę.png"), b"\x89PNG raw");
        assert_eq!(read("3D/big.model"), big);
        assert_eq!(read("empty"), b"");
        let entry = archive.by_name("Metadata/ąę.png").unwrap();
        assert_eq!(entry.compression(), zip::CompressionMethod::Stored);
        let t = entry.last_modified().unwrap();
        assert_eq!((t.year(), t.month(), t.day()), (2026, 12, 19));
        assert_eq!((t.hour(), t.minute(), t.second()), (18, 30, 12));
        bytes
    }

    #[test]
    fn entries_read_back_with_the_zip_crate() {
        let bytes = round_trip(u64::from(u32::MAX));
        // No zip64 records in a small file.
        assert!(!bytes.windows(4).any(|w| w == ZIP64_END_SIG.to_le_bytes()));
    }

    #[test]
    fn zip64_records_read_back_when_forced() {
        let bytes = round_trip(100);
        let at = bytes
            .windows(4)
            .rposition(|w| w == ZIP64_END_SIG.to_le_bytes())
            .expect("a zip64 end record");
        let u64_at = |i: usize| u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
        assert_eq!(u64_at(at + 4), 44, "record size");
        assert_eq!(u64_at(at + 24), 4, "entries on this disk");
        assert_eq!(u64_at(at + 32), 4, "entries");
        let locator = at + 56;
        assert_eq!(
            &bytes[locator..locator + 4],
            ZIP64_LOCATOR_SIG.to_le_bytes()
        );
        assert_eq!(u64_at(locator + 8), at as u64);
        // The streamed entry's local header carries its sizes in zip64.
        let name = b"3D/big.model";
        let header = bytes.windows(name.len()).position(|w| w == name).unwrap() - 30;
        assert_eq!(&bytes[header + 18..header + 26], [0xff; 8]);
        assert_eq!(&bytes[header + 30 + name.len()..][..4], [1, 0, 16, 0]);
        assert_eq!(
            u64_at(header + 30 + name.len() + 4),
            text(20_000).len() as u64
        );
    }

    #[test]
    fn deflate_pieces_join_into_one_stream() {
        let data = text(5_000);
        for level in [1, 6, 9] {
            let mut joined = Vec::new();
            let pieces: Vec<&[u8]> = data.chunks(777).collect();
            for (i, p) in pieces.iter().enumerate() {
                joined.extend(deflate(p, level, i + 1 == pieces.len()).unwrap());
            }
            let mut back = Vec::new();
            flate2::read::DeflateDecoder::new(&joined[..])
                .read_to_end(&mut back)
                .unwrap();
            assert_eq!(back, data);
        }
    }
}
