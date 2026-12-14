//! A small ustar writer and reader (no external tar crate).
//!
//! The writer emits what a `.unitypackage` needs: POSIX ustar headers, names without a
//! leading `./`, directory entries with a trailing slash, one fixed mtime, uid/gid 0 and
//! the standard checksum. The reader also understands GNU long names (`L`), pax `path`
//! records (`x`) and the ustar `prefix` field, because packages made by other tools use them.

use anyhow::{anyhow, bail, ensure, Result};

const BLOCK: usize = 512;

/// What a tar entry is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A regular file.
    File,
    /// A directory.
    Dir,
}

/// One entry read from an archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TarEntry {
    /// The path without a leading `./` and without a trailing `/`.
    pub name: String,
    /// File or directory.
    pub kind: Kind,
    /// File contents (empty for directories).
    pub data: Vec<u8>,
}

/// Builds a tar archive in memory.
pub struct TarWriter {
    out: Vec<u8>,
    mtime: u64,
}

impl TarWriter {
    /// A writer that stamps every entry with `mtime` (seconds since the epoch).
    pub fn new(mtime: u64) -> TarWriter {
        TarWriter {
            out: Vec::new(),
            mtime,
        }
    }

    /// Append a directory entry; `name` gets a trailing slash.
    pub fn dir(&mut self, name: &str) -> Result<()> {
        self.entry(
            &format!("{}/", name.trim_end_matches('/')),
            b'5',
            0o755,
            &[],
        )
    }

    /// Append a regular file.
    pub fn file(&mut self, name: &str, data: &[u8]) -> Result<()> {
        self.entry(name, b'0', 0o644, data)
    }

    fn entry(&mut self, name: &str, flag: u8, mode: u32, data: &[u8]) -> Result<()> {
        let (prefix, short) = split_name(name)?;
        let mut h = [0u8; BLOCK];
        put(&mut h[0..100], short.as_bytes());
        octal(&mut h[100..108], u64::from(mode));
        octal(&mut h[108..116], 0);
        octal(&mut h[116..124], 0);
        octal(&mut h[124..136], data.len() as u64);
        octal(&mut h[136..148], self.mtime);
        h[148..156].fill(b' ');
        h[156] = flag;
        h[257..263].copy_from_slice(b"ustar\0");
        h[263..265].copy_from_slice(b"00");
        put(&mut h[345..500], prefix.as_bytes());
        let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
        let digits = format!("{sum:06o}");
        h[148..154].copy_from_slice(digits.as_bytes());
        h[154] = 0;
        h[155] = b' ';
        self.out.extend_from_slice(&h);
        self.out.extend_from_slice(data);
        self.out
            .resize(self.out.len() + (BLOCK - data.len() % BLOCK) % BLOCK, 0);
        Ok(())
    }

    /// Append the two zero blocks that end an archive and return the bytes.
    pub fn finish(mut self) -> Vec<u8> {
        self.out.resize(self.out.len() + 2 * BLOCK, 0);
        self.out
    }
}

fn put(field: &mut [u8], bytes: &[u8]) {
    field[..bytes.len()].copy_from_slice(bytes);
}

/// `width - 1` octal digits followed by a NUL.
fn octal(field: &mut [u8], v: u64) {
    let width = field.len() - 1;
    let s = format!("{v:0width$o}");
    let digits = s.as_bytes();
    let from = digits.len().saturating_sub(width);
    field[..width].copy_from_slice(&digits[from..]);
    field[width] = 0;
}

/// Split a path into the ustar `(prefix, name)` pair; names up to 100 bytes need no prefix.
fn split_name(name: &str) -> Result<(&str, &str)> {
    if name.len() <= 100 {
        return Ok(("", name));
    }
    let trimmed = name.trim_end_matches('/');
    for (i, _) in trimmed.match_indices('/') {
        let (prefix, rest) = (&name[..i], &name[i + 1..]);
        if prefix.len() <= 155 && rest.len() <= 100 {
            return Ok((prefix, rest));
        }
    }
    bail!("tar entry name too long for ustar: {name}")
}

/// Parse a whole (already decompressed) archive.
pub fn read_all(buf: &[u8]) -> Result<Vec<TarEntry>> {
    let mut entries = Vec::new();
    let mut pos = 0usize;
    let mut long_name: Option<String> = None;
    let mut pax_path: Option<String> = None;
    while pos + BLOCK <= buf.len() {
        let h = &buf[pos..pos + BLOCK];
        if h.iter().all(|&b| b == 0) {
            break;
        }
        ensure!(checksum_ok(h), "tar header at byte {pos}: bad checksum");
        let size = parse_size(&h[124..136])?;
        let start = pos + BLOCK;
        let end = start
            .checked_add(size)
            .filter(|&e| e <= buf.len())
            .ok_or_else(|| anyhow!("tar entry at byte {pos}: data runs past the end"))?;
        let data = &buf[start..end];
        pos = start + size.div_ceil(BLOCK) * BLOCK;
        match h[156] {
            b'L' => long_name = Some(cstr(data)),
            b'x' => pax_path = pax_path_record(data).or(pax_path),
            b'g' => {}
            flag => {
                let mut name = long_name
                    .take()
                    .or_else(|| pax_path.take())
                    .unwrap_or_else(|| ustar_name(h));
                let kind = if flag == b'5' || name.ends_with('/') {
                    Kind::Dir
                } else {
                    Kind::File
                };
                while name.starts_with("./") {
                    name.drain(..2);
                }
                let name = name.trim_end_matches('/').to_owned();
                if matches!(flag, b'0' | 0 | b'5' | b'7') {
                    let data = if kind == Kind::Dir {
                        Vec::new()
                    } else {
                        data.to_vec()
                    };
                    entries.push(TarEntry { name, kind, data });
                }
            }
        }
    }
    Ok(entries)
}

fn cstr(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

fn ustar_name(h: &[u8]) -> String {
    let name = cstr(&h[0..100]);
    let is_ustar = &h[257..262] == b"ustar";
    let prefix = if is_ustar {
        cstr(&h[345..500])
    } else {
        String::new()
    };
    if prefix.is_empty() {
        name
    } else {
        format!("{prefix}/{name}")
    }
}

fn checksum_ok(h: &[u8]) -> bool {
    let stored = cstr(&h[148..156]);
    let Ok(stored) = u32::from_str_radix(stored.trim(), 8) else {
        return false;
    };
    let sum: u32 = h
        .iter()
        .enumerate()
        .map(|(i, &b)| {
            if (148..156).contains(&i) {
                32
            } else {
                u32::from(b)
            }
        })
        .sum();
    sum == stored
}

fn parse_size(field: &[u8]) -> Result<usize> {
    if field[0] & 0x80 != 0 {
        let mut v = u64::from(field[0] & 0x7f);
        for &b in &field[1..] {
            v = v
                .checked_mul(256)
                .and_then(|x| x.checked_add(u64::from(b)))
                .ok_or_else(|| anyhow!("tar size overflows"))?;
        }
        return usize::try_from(v).map_err(|_| anyhow!("tar size too large"));
    }
    let s = cstr(field);
    let s = s.trim();
    if s.is_empty() {
        return Ok(0);
    }
    let v = u64::from_str_radix(s, 8).map_err(|_| anyhow!("bad tar size field {s:?}"))?;
    usize::try_from(v).map_err(|_| anyhow!("tar size too large"))
}

/// The `path=` record of a pax extended header (`<len> path=<value>\n`).
fn pax_path_record(data: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(data);
    text.lines().find_map(|line| {
        let (_, kv) = line.split_once(' ')?;
        kv.strip_prefix("path=").map(str::to_owned)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut w = TarWriter::new(1_700_000_000);
        w.dir("abc").unwrap();
        w.file("abc/asset", b"hello").unwrap();
        w.file("abc/empty", b"").unwrap();
        let bytes = w.finish();
        assert_eq!(bytes.len() % BLOCK, 0);
        let got = read_all(&bytes).unwrap();
        assert_eq!(got.len(), 3);
        assert_eq!(got[0].kind, Kind::Dir);
        assert_eq!(got[0].name, "abc");
        assert_eq!(got[1].data, b"hello");
        assert!(got[2].data.is_empty());
    }

    #[test]
    fn header_fields() {
        let mut w = TarWriter::new(0);
        w.dir("g").unwrap();
        let b = w.finish();
        assert_eq!(&b[0..2], b"g/");
        assert_eq!(&b[257..263], b"ustar\0");
        assert_eq!(b[156], b'5');
        assert_eq!(&b[100..107], b"0000755");
        assert!(checksum_ok(&b[..BLOCK]));
    }

    #[test]
    fn corrupt_checksum_is_an_error() {
        let mut w = TarWriter::new(0);
        w.file("a", b"x").unwrap();
        let mut b = w.finish();
        b[0] = b'z';
        assert!(read_all(&b).is_err());
    }

    #[test]
    fn long_names_use_the_prefix_field() {
        let dir = "d".repeat(60);
        let name = format!("{dir}/{dir}/{}", "f".repeat(40));
        let mut w = TarWriter::new(0);
        w.file(&name, b"1").unwrap();
        let got = read_all(&w.finish()).unwrap();
        assert_eq!(got[0].name, name);
    }

    #[test]
    fn truncated_input_is_an_error() {
        let mut w = TarWriter::new(0);
        w.file("a", &[1u8; 2000]).unwrap();
        let b = w.finish();
        assert!(read_all(&b[..700]).is_err());
    }
}
