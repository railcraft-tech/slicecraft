//! Fast reading of a model file's mesh data.
//!
//! The [`Splitter`] reads the inflated model text on the calling thread.
//! Everything outside `<vertices>` and `<triangles>` elements (the
//! "skeleton": objects, components, metadata, the build) it keeps, in order,
//! for quick-xml. The contents of those elements ("runs") it cuts at element
//! boundaries into chunks that workers parse with [`parse_chunk`], a byte
//! scanner that knows only `<vertex>` and `<triangle>`.

use std::borrow::Cow;
use std::io::Read;

use anyhow::{anyhow, bail, Context, Result};
use memchr::{memchr, memchr2_iter, memmem, memrchr};
use slicecraft_domain::scene::Painted;

use super::numbers::{parse_f32, parse_u32};
use super::read::other_paint_name;

/// Mesh data from one chunk, or a whole run of them. Paint indices count
/// from its first triangle.
#[derive(Debug, Default)]
pub(super) struct MeshData {
    pub vertices: Vec<[f32; 3]>,
    pub triangles: Vec<[u32; 3]>,
    pub paint: Vec<(u32, Box<str>)>,
    pub other_paint: Vec<(&'static str, Painted)>,
    /// Triangles counted but not kept ([`parse_chunk`] with `light`).
    pub counted: usize,
}

impl MeshData {
    /// Add `more` after this.
    pub fn append(&mut self, more: MeshData) {
        self.counted += more.counted;
        let offset = self.triangles.len() as u32;
        if self.vertices.is_empty() {
            self.vertices = more.vertices;
        } else {
            self.vertices.extend_from_slice(&more.vertices);
        }
        if self.triangles.is_empty() {
            self.triangles = more.triangles;
        } else {
            self.triangles.extend_from_slice(&more.triangles);
        }
        let shift = move |(t, p): (u32, Box<str>)| (t + offset, p);
        self.paint.extend(more.paint.into_iter().map(shift));
        for (name, list) in more.other_paint {
            match self.other_paint.iter_mut().find(|(n, _)| *n == name) {
                Some((_, mine)) => mine.extend(list.into_iter().map(shift)),
                None => self
                    .other_paint
                    .push((name, list.into_iter().map(shift).collect())),
            }
        }
    }
}

/// Cuts a model file into its skeleton and chunks of mesh runs.
pub(super) struct Splitter<R: Read> {
    input: R,
    buf: Vec<u8>,
    /// Where the unread part of `buf` starts.
    pos: usize,
    eof: bool,
    chunk: usize,
    /// The text outside runs, with each run's start and end tags.
    pub skeleton: Vec<u8>,
    /// `</` and the element name, while inside a run.
    run_end: Option<Vec<u8>>,
    /// Runs started so far.
    pub runs: usize,
}

/// A bit more text to look at when a token is cut off.
const STEP: usize = 64 << 10;

impl<R: Read> Splitter<R> {
    /// Chunks of about `chunk` bytes.
    pub fn new(input: R, chunk: usize) -> Self {
        Self {
            input,
            buf: Vec::with_capacity(chunk + STEP),
            pos: 0,
            eof: false,
            chunk: chunk.max(16),
            skeleton: Vec::new(),
            run_end: None,
            runs: 0,
        }
    }

    /// Read until `want` unread bytes are buffered, or the end.
    fn fill(&mut self, want: usize) -> Result<()> {
        if self.pos > 0 && self.pos * 2 >= self.buf.len() {
            self.buf.drain(..self.pos);
            self.pos = 0;
        }
        let have = self.buf.len() - self.pos;
        if self.eof || have >= want {
            return Ok(());
        }
        let need = want - have;
        let got = (&mut self.input)
            .take(need as u64)
            .read_to_end(&mut self.buf)?;
        if got < need {
            self.eof = true;
        }
        Ok(())
    }

    /// The next chunk of a run, and the run's number; `None` at the end.
    pub fn next_chunk(&mut self) -> Result<Option<(usize, Vec<u8>)>> {
        loop {
            if self.run_end.is_some() {
                if let Some(chunk) = self.run_chunk()? {
                    return Ok(Some((self.runs - 1, chunk)));
                }
            } else if !self.skeleton_until_run()? {
                return Ok(None);
            }
        }
    }

    /// Copy skeleton text until a run starts (true) or the file ends.
    fn skeleton_until_run(&mut self) -> Result<bool> {
        loop {
            let unread = &self.buf[self.pos..];
            let Some(lt) = memchr(b'<', unread) else {
                self.skeleton.extend_from_slice(unread);
                self.pos = self.buf.len();
                if self.eof {
                    return Ok(false);
                }
                self.fill(STEP)?;
                continue;
            };
            self.skeleton.extend_from_slice(&unread[..lt]);
            self.pos += lt;
            let have = self.buf.len() - self.pos;
            if have < 16 && !self.eof {
                self.fill(STEP)?;
                continue;
            }
            match token(&self.buf[self.pos..]) {
                None if self.eof => {
                    // Cut off: quick-xml reports it.
                    self.skeleton.extend_from_slice(&self.buf[self.pos..]);
                    self.pos = self.buf.len();
                    return Ok(false);
                }
                None => self.fill(have + STEP)?,
                Some((len, run)) => {
                    self.skeleton
                        .extend_from_slice(&self.buf[self.pos..self.pos + len]);
                    self.pos += len;
                    if let Some(name) = run {
                        let mut end = b"</".to_vec();
                        end.extend_from_slice(&name);
                        self.run_end = Some(end);
                        self.runs += 1;
                        return Ok(true);
                    }
                }
            }
        }
    }

    /// The next chunk of the current run, or `None` when it has ended.
    fn run_chunk(&mut self) -> Result<Option<Vec<u8>>> {
        if self.pos > 0 {
            self.buf.drain(..self.pos);
            self.pos = 0;
        }
        let mut want = self.chunk;
        loop {
            self.fill(want)?;
            let end_tag = self.run_end.as_deref().expect("in a run");
            let (end, cut) = find_cut(&self.buf, end_tag);
            if let Some(end) = end {
                self.run_end = None;
                return Ok((end > 0).then(|| self.take(end)));
            }
            if self.eof {
                bail!(
                    "the file ends inside <{}>",
                    String::from_utf8_lossy(&end_tag[2..])
                );
            }
            if cut > 0 {
                return Ok(Some(self.take(cut)));
            }
            // One element longer than the buffer.
            want = self.buf.len() * 2;
        }
    }

    /// The first `n` buffered bytes; the rest stays.
    fn take(&mut self, n: usize) -> Vec<u8> {
        let mut rest = Vec::with_capacity(self.chunk + STEP);
        rest.extend_from_slice(&self.buf[n..]);
        let mut chunk = std::mem::replace(&mut self.buf, rest);
        chunk.truncate(n);
        chunk
    }
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

/// Up to the first colon, as quick-xml takes local names.
fn local(name: &[u8]) -> &[u8] {
    match memchr(b':', name) {
        Some(i) => &name[i + 1..],
        None => name,
    }
}

fn find(data: &[u8], from: usize, what: &[u8]) -> Option<usize> {
    memmem::find(data.get(from..)?, what).map(|i| from + i)
}

/// The length of the markup token `data` starts with (at a `<`), if it is
/// all there, and the element name when it starts a run.
fn token(data: &[u8]) -> Option<(usize, Option<Vec<u8>>)> {
    if data.starts_with(b"<!--") {
        return find(data, 4, b"-->").map(|e| (e + 3, None));
    }
    if data.starts_with(b"<![CDATA[") {
        return find(data, 9, b"]]>").map(|e| (e + 3, None));
    }
    if data.starts_with(b"<?") {
        return find(data, 2, b"?>").map(|e| (e + 2, None));
    }
    if data.starts_with(b"<!") {
        // A declaration: brackets and quotes may hide a `>`.
        let (mut depth, mut quote) = (0usize, None);
        for (i, &b) in data.iter().enumerate().skip(2) {
            match (quote, b) {
                (Some(q), _) if b == q => quote = None,
                (Some(_), _) => {}
                (None, b'"' | b'\'') => quote = Some(b),
                (None, b'[') => depth += 1,
                (None, b']') => depth = depth.saturating_sub(1),
                (None, b'>') if depth == 0 => return Some((i + 1, None)),
                _ => {}
            }
        }
        return None;
    }
    if data.starts_with(b"</") {
        return memchr(b'>', data).map(|e| (e + 1, None));
    }
    let end = tag_end(data, 1)?;
    let name_end = data[1..]
        .iter()
        .position(|&b| is_space(b) || b == b'/' || b == b'>')
        .map_or(data.len(), |i| i + 1);
    let name = &data[1..name_end];
    let run = matches!(local(name), b"vertices" | b"triangles") && data[end - 1] != b'/';
    Some((end + 1, run.then(|| name.to_vec())))
}

/// The `>` that ends the tag whose attributes start at `from`.
fn tag_end(data: &[u8], from: usize) -> Option<usize> {
    let mut i = from;
    loop {
        let at = i + data
            .get(i..)?
            .iter()
            .position(|&b| matches!(b, b'>' | b'"' | b'\''))?;
        if data[at] == b'>' {
            return Some(at);
        }
        i = at + 1 + memchr(data[at], &data[at + 1..])? + 1;
    }
}

/// Where the run's end tag is in `data`, if it is there, and otherwise the
/// last element boundary to cut at. Attribute values cannot hold `<`, so
/// every `<` starts markup, unless comments, CDATA, or processing
/// instructions are about; then the markup is walked one by one.
fn find_cut(data: &[u8], end_tag: &[u8]) -> (Option<usize>, usize) {
    let special = memchr2_iter(b'!', b'?', data).any(|i| i > 0 && data[i - 1] == b'<');
    if special {
        return find_cut_slow(data, end_tag);
    }
    for at in memmem::find_iter(data, end_tag) {
        match data.get(at + end_tag.len()) {
            Some(&b) if b == b'>' || is_space(b) => return (Some(at), at),
            Some(_) => {}
            None => break,
        }
    }
    (None, memrchr(b'<', data).unwrap_or(0))
}

fn find_cut_slow(data: &[u8], end_tag: &[u8]) -> (Option<usize>, usize) {
    let mut i = 0;
    let mut last = 0;
    while let Some(off) = memchr(b'<', &data[i..]) {
        let at = i + off;
        last = at;
        let rest = &data[at..];
        // Markup cut off at the end of `data` matches nothing here and is
        // taken for an element: the cut goes before it either way.
        if rest.starts_with(end_tag) {
            match rest.get(end_tag.len()) {
                Some(&b) if b == b'>' || is_space(b) => return (Some(at), at),
                None => break,
                Some(_) => {}
            }
        }
        let skip = if rest.starts_with(b"<!--") {
            find(rest, 4, b"-->").map(|e| e + 3)
        } else if rest.starts_with(b"<![CDATA[") {
            find(rest, 9, b"]]>").map(|e| e + 3)
        } else if rest.starts_with(b"<?") {
            find(rest, 2, b"?>").map(|e| e + 2)
        } else {
            Some(1)
        };
        match skip {
            Some(n) => i = at + n,
            None => break,
        }
    }
    (None, last)
}

/// Text of an attribute value, unescaped.
fn text(raw: &[u8]) -> Result<Cow<'_, str>> {
    let s = std::str::from_utf8(raw).context("attribute is not UTF-8")?;
    Ok(if s.contains('&') {
        Cow::Owned(quick_xml::escape::unescape(s)?.into_owned())
    } else {
        Cow::Borrowed(s)
    })
}

/// Call `f` with each attribute's local name and raw value, from `i` to the
/// end of the tag. Returns where the tag ends.
fn attributes<'a>(
    data: &'a [u8],
    mut i: usize,
    mut f: impl FnMut(&'a [u8], &'a [u8]),
) -> Result<usize> {
    let cut = || anyhow!("a tag is cut off");
    loop {
        while data.get(i).copied().is_some_and(is_space) {
            i += 1;
        }
        match *data.get(i).ok_or_else(cut)? {
            b'>' => return Ok(i + 1),
            b'/' => {
                if data.get(i + 1) != Some(&b'>') {
                    bail!("'/' inside a tag");
                }
                return Ok(i + 2);
            }
            _ => {}
        }
        let start = i;
        while data
            .get(i)
            .is_some_and(|&b| b != b'=' && !is_space(b) && b != b'>' && b != b'/')
        {
            i += 1;
        }
        let name = &data[start..i];
        while data.get(i).copied().is_some_and(is_space) {
            i += 1;
        }
        if data.get(i) != Some(&b'=') {
            bail!("attribute {} has no value", String::from_utf8_lossy(name));
        }
        i += 1;
        while data.get(i).copied().is_some_and(is_space) {
            i += 1;
        }
        let quote = *data.get(i).ok_or_else(cut)?;
        if quote != b'"' && quote != b'\'' {
            bail!("attribute {} is not quoted", String::from_utf8_lossy(name));
        }
        let len = memchr(quote, &data[i + 1..]).ok_or_else(cut)?;
        f(local(name), &data[i + 1..i + 1 + len]);
        i += len + 2;
    }
}

fn number<T>(
    raw: Option<&[u8]>,
    element: &str,
    name: &str,
    parse: fn(&str) -> Option<T>,
) -> Result<T> {
    let raw = raw.ok_or_else(|| anyhow!("{element} without {name}"))?;
    let s = text(raw)?;
    parse(&s).ok_or_else(|| anyhow!("attribute {name} = '{s}' is not a number"))
}

/// The vertices and triangles in a chunk of a run. Other elements there
/// are skipped. With `light`, triangles are only counted and their colour
/// paint codes listed once each (as triangle 0): enough for sizes and slots.
pub(super) fn parse_chunk(data: &[u8], light: bool) -> Result<MeshData> {
    let mut out = MeshData::default();
    let mut codes: std::collections::HashSet<&[u8]> = std::collections::HashSet::new();
    let mut others: Vec<(&'static str, &[u8])> = Vec::new();
    let mut i = 0;
    while let Some(off) = memchr(b'<', &data[i..]) {
        let at = i + off;
        let rest = &data[at..];
        let skip = |from: usize, what: &[u8]| {
            find(rest, from, what)
                .map(|e| at + e + what.len())
                .ok_or_else(|| anyhow!("markup is cut off"))
        };
        if rest.starts_with(b"<!--") {
            i = skip(4, b"-->")?;
            continue;
        }
        if rest.starts_with(b"<![CDATA[") {
            i = skip(9, b"]]>")?;
            continue;
        }
        if rest.starts_with(b"<?") {
            i = skip(2, b"?>")?;
            continue;
        }
        if rest.starts_with(b"<!") || rest.starts_with(b"</") {
            i = skip(2, b">")?;
            continue;
        }
        let name_end = rest[1..]
            .iter()
            .position(|&b| is_space(b) || b == b'/' || b == b'>')
            .map_or(rest.len(), |p| p + 1);
        let from = at + name_end;
        match local(&rest[1..name_end]) {
            b"vertex" => {
                let mut xyz: [Option<&[u8]>; 3] = [None; 3];
                i = attributes(data, from, |name, value| {
                    let slot = match name {
                        b"x" => &mut xyz[0],
                        b"y" => &mut xyz[1],
                        b"z" => &mut xyz[2],
                        _ => return,
                    };
                    slot.get_or_insert(value);
                })?;
                let x = number(xyz[0], "vertex", "x", parse_f32)?;
                let y = number(xyz[1], "vertex", "y", parse_f32)?;
                let z = number(xyz[2], "vertex", "z", parse_f32)?;
                if !(x.is_finite() && y.is_finite() && z.is_finite()) {
                    bail!("a vertex coordinate is not a number");
                }
                out.vertices.push([x, y, z]);
            }
            b"triangle" if light => {
                let (mut color, mut mmu) = (None, None);
                i = attributes(data, from, |name, value| match name {
                    b"paint_color" => {
                        color.get_or_insert(value);
                    }
                    b"mmu_segmentation" => {
                        mmu.get_or_insert(value);
                    }
                    _ => {}
                })?;
                out.counted += 1;
                if let Some(code) = color.or(mmu).filter(|c| !c.is_empty()) {
                    if codes.insert(code) {
                        out.paint.push((0, text(code)?.into()));
                    }
                }
            }
            b"triangle" => {
                let mut v: [Option<&[u8]>; 3] = [None; 3];
                let (mut color, mut mmu) = (None, None);
                others.clear();
                i = attributes(data, from, |name, value| {
                    let slot = match name {
                        b"v1" => &mut v[0],
                        b"v2" => &mut v[1],
                        b"v3" => &mut v[2],
                        b"paint_color" => &mut color,
                        b"mmu_segmentation" => &mut mmu,
                        _ => {
                            if let Some(other) = other_paint_name(name) {
                                others.push((other, value));
                            }
                            return;
                        }
                    };
                    slot.get_or_insert(value);
                })?;
                let v1 = number(v[0], "triangle", "v1", parse_u32)?;
                let v2 = number(v[1], "triangle", "v2", parse_u32)?;
                let v3 = number(v[2], "triangle", "v3", parse_u32)?;
                let t = out.triangles.len() as u32;
                out.triangles.push([v1, v2, v3]);
                if let Some(code) = color.or(mmu) {
                    if !code.is_empty() {
                        out.paint.push((t, text(code)?.into()));
                    }
                }
                for &(name, value) in &others {
                    if value.is_empty() {
                        continue;
                    }
                    let code: Box<str> = text(value)?.into();
                    match out.other_paint.iter_mut().find(|(n, _)| *n == name) {
                        Some((_, list)) => list.push((t, code)),
                        None => out.other_paint.push((name, vec![(t, code)])),
                    }
                }
            }
            _ => i = attributes(data, from, |_, _| {})?,
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(xml: &str, chunk: usize) -> (Vec<(usize, String)>, String) {
        let mut s = Splitter::new(xml.as_bytes(), chunk);
        let mut chunks = Vec::new();
        while let Some((run, bytes)) = s.next_chunk().unwrap() {
            chunks.push((run, String::from_utf8(bytes).unwrap()));
        }
        (chunks, String::from_utf8(s.skeleton).unwrap())
    }

    #[test]
    fn runs_leave_the_skeleton_and_cut_at_elements() {
        let xml = "<?xml version=\"1.0\"?><!-- <vertices> --><m:model a='>'><m:vertices>\n<vertex x=\"1\" y=\"2\" z=\"3\"/>\n<vertex x=\"4\" y=\"5\" z=\"6\"/>\n</m:vertices ><triangles/><triangles><!-- </triangles> --><triangle v1=\"0\" v2=\"1\" v3=\"0\"/></triangles></m:model>";
        for chunk in [16, 20, 40, 1000] {
            let (chunks, skeleton) = split(xml, chunk);
            assert_eq!(
                skeleton,
                "<?xml version=\"1.0\"?><!-- <vertices> --><m:model a='>'><m:vertices></m:vertices ><triangles/><triangles></triangles></m:model>",
                "{chunk}"
            );
            let joined = |run| {
                chunks
                    .iter()
                    .filter(|(r, _)| *r == run)
                    .map(|(_, c)| c.as_str())
                    .collect::<String>()
            };
            assert_eq!(
                joined(0),
                "\n<vertex x=\"1\" y=\"2\" z=\"3\"/>\n<vertex x=\"4\" y=\"5\" z=\"6\"/>\n"
            );
            assert_eq!(
                joined(1),
                "<!-- </triangles> --><triangle v1=\"0\" v2=\"1\" v3=\"0\"/>"
            );
            for (_, c) in &chunks {
                parse_chunk(c.as_bytes(), false).unwrap();
            }
        }
    }

    #[test]
    fn the_chunk_parser_reads_any_attribute_form() {
        let data = "\n <vertex\n z='3.5'\ty = \"-2\" x=\"1e-3\"></vertex><a:vertex a:x=\"&#49;\" y=\"0\" z=\"0\" extra=\"&amp;\"/>\
            <!-- <vertex x=\"9\"/> --><triangle v3=\"2\" v1=\"0\" v2=' 1 ' paint_color=\"4&amp;\" mmu_segmentation=\"8\" slic3rpe:custom_supports=\"C\" paint_seam=\"\"/>\
            <triangle v1=\"0\" v2=\"1\" v3=\"2\" paint_color=\"\" slic3rpe:mmu_segmentation=\"8\" paint_supports=\"4\"/>\
            <triangle v1=\"0\" v2=\"1\" v3=\"2\" slic3rpe:mmu_segmentation=\"8\"/>";
        let m = parse_chunk(data.as_bytes(), false).unwrap();
        let light = parse_chunk(data.as_bytes(), true).unwrap();
        assert_eq!(light.vertices, m.vertices);
        assert!(light.triangles.is_empty());
        assert_eq!(light.counted, 3);
        assert_eq!(light.paint, vec![(0, "4&".into()), (0, "8".into())]);
        assert_eq!(m.vertices, vec![[1e-3, -2.0, 3.5], [1.0, 0.0, 0.0]]);
        assert_eq!(m.triangles, vec![[0, 1, 2]; 3]);
        assert_eq!(m.paint, vec![(0, "4&".into()), (2, "8".into())]);
        assert_eq!(
            m.other_paint,
            vec![("paint_supports", vec![(0, "C".into()), (1, "4".into())])]
        );
        let err = |s: &str| parse_chunk(s.as_bytes(), false).unwrap_err().to_string();
        assert_eq!(err("<vertex y=\"1\" z=\"1\"/>"), "vertex without x");
        assert_eq!(
            err("<vertex x=\"a\" y=\"1\" z=\"1\"/>"),
            "attribute x = 'a' is not a number"
        );
        assert_eq!(
            err("<vertex x=\"inf\" y=\"1\" z=\"1\"/>"),
            "a vertex coordinate is not a number"
        );
        assert_eq!(err("<triangle v1=\"0\" v2=\"1\"/>"), "triangle without v3");
        assert_eq!(
            err("<triangle v1=\"0\" v2=\"-1\" v3=\"1\"/>"),
            "attribute v2 = '-1' is not a number"
        );
    }
}
