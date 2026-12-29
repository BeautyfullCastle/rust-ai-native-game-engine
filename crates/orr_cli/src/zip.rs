//! The ZIP file of `orr pack --zip`. The same files always give the same bytes: it holds no times and no user names.

use std::fs::File;
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

use flate2::write::DeflateEncoder;
use flate2::{Compression, Crc};

const LOCAL: u32 = 0x0403_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const END: u32 = 0x0605_4b50;
/// Version 2.0 of the format: folders and deflate.
const VERSION: u16 = 20;
/// The high byte says that the file modes below are Unix modes.
const MADE_BY: u16 = 3 << 8 | VERSION;
const UTF8_NAMES: u16 = 1 << 11;
const DEFLATE: u16 = 8;
/// 1980-01-01, the first day the format can write; a zero is no valid date.
const DATE: u16 = 1 << 5 | 1;
const FILE: u32 = 0o100_644;
const PROGRAM: u32 = 0o100_755;

struct Entry {
    name: String,
    mode: u32,
    crc: u32,
    packed: u32,
    size: u32,
    offset: u32,
}

/// Writes `files` (paths inside `source`, with `/`) into `out`, all under the folder `top`.
/// The file `program` keeps its right to run when a player on Linux unpacks it.
pub fn write(out: &mut File, source: &Path, top: &str, files: &[String], program: &str) -> io::Result<()> {
    let mut out = BufWriter::new(out);
    let mut entries = Vec::with_capacity(files.len());
    for file in files {
        let mode = if file == program { PROGRAM } else { FILE };
        let entry = add(&mut out, &source.join(file), format!("{top}/{file}"), mode);
        entries.push(entry.map_err(|e| io::Error::new(e.kind(), format!("{file}: {e}")))?);
    }
    let start = small(out.stream_position()?)?;
    for entry in &entries {
        put32(&mut out, &[CENTRAL])?;
        put16(&mut out, &[MADE_BY])?;
        describe(&mut out, entry)?;
        put16(&mut out, &[0, 0, 0])?; // no comment, disk 0, no text flag
        put32(&mut out, &[entry.mode << 16, entry.offset])?;
        out.write_all(entry.name.as_bytes())?;
    }
    let length = small(out.stream_position()?)? - start;
    // 65,535 itself marks the larger ZIP64 format.
    let count = u16::try_from(entries.len()).ok().filter(|n| *n < u16::MAX).ok_or_else(|| too_large("65,534 files"))?;
    put32(&mut out, &[END])?;
    put16(&mut out, &[0, 0, count, count])?;
    put32(&mut out, &[length, start])?;
    put16(&mut out, &[0])?;
    out.flush()
}

fn add<W: Write + Seek>(out: &mut W, source: &Path, name: String, mode: u32) -> io::Result<Entry> {
    let mut entry = Entry { name, mode, crc: 0, packed: 0, size: 0, offset: small(out.stream_position()?)? };
    local_header(out, &entry)?;
    let data = out.stream_position()?;
    let mut from = File::open(source)?;
    let mut encoder = DeflateEncoder::new(&mut *out, Compression::default());
    let mut crc = Crc::new();
    let mut size = 0u64;
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = match from.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        crc.update(&buffer[..read]);
        size += read as u64;
        encoder.write_all(&buffer[..read])?;
    }
    encoder.finish()?;
    let end = out.stream_position()?;
    (entry.crc, entry.size, entry.packed) = (crc.sum(), small(size)?, small(end - data)?);
    // The header comes before the data, but its sizes are known only now.
    out.seek(SeekFrom::Start(u64::from(entry.offset)))?;
    local_header(out, &entry)?;
    out.seek(SeekFrom::Start(end))?;
    Ok(entry)
}

fn local_header(out: &mut impl Write, entry: &Entry) -> io::Result<()> {
    put32(out, &[LOCAL])?;
    describe(out, entry)?;
    out.write_all(entry.name.as_bytes())
}

/// The fields that both headers of a file share.
fn describe(out: &mut impl Write, entry: &Entry) -> io::Result<()> {
    let name = u16::try_from(entry.name.len()).map_err(|_| io::Error::other("the file name is too long for a ZIP file"))?;
    put16(out, &[VERSION, UTF8_NAMES, DEFLATE, 0, DATE])?;
    put32(out, &[entry.crc, entry.packed, entry.size])?;
    put16(out, &[name, 0])
}

/// The plain format holds 32-bit sizes; the largest value marks ZIP64.
fn small(value: u64) -> io::Result<u32> {
    u32::try_from(value).ok().filter(|v| *v < u32::MAX).ok_or_else(|| too_large("4 GB"))
}

fn too_large(limit: &str) -> io::Error {
    io::Error::other(format!("the game is larger than a ZIP file can hold ({limit}); pack it without --zip"))
}

fn put16(out: &mut impl Write, values: &[u16]) -> io::Result<()> {
    values.iter().try_for_each(|v| out.write_all(&v.to_le_bytes()))
}

fn put32(out: &mut impl Write, values: &[u32]) -> io::Result<()> {
    values.iter().try_for_each(|v| out.write_all(&v.to_le_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_at_the_limit_are_refused() {
        assert_eq!(small(u64::from(u32::MAX) - 1).unwrap(), u32::MAX - 1);
        assert!(small(u64::from(u32::MAX)).unwrap_err().to_string().contains("without --zip"));
    }
}
