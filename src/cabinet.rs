//! Reads every file of a cabinet (.cab, and so a OneNote .onepkg) in one
//! pass.
//!
//! The cab crate decompresses a folder from its start for each file it is
//! asked for, so reading all the files of a package that keeps them in one
//! compressed folder (as OneNote does) decompresses it again and again: a
//! large notebook package took 14 seconds to open instead of 2. This reads
//! each folder once, in order. Folders compressed with anything other than
//! MSZIP, and cabinets that span several files, are left to the cab crate.

use std::io::{Error, ErrorKind, Result};

/// The most a single file may hold, and all the files together.
const LIMIT: u64 = 4 << 30;
/// MSZIP blocks hold at most 32 KiB of data, and keep the last 32 KiB of
/// output as the history for the next block.
const WINDOW: usize = 32 * 1024;

fn bad(why: &str) -> Error {
    Error::new(ErrorKind::InvalidData, format!("The package is damaged: {why}."))
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8], at: usize) -> Result<Self> {
        if at > data.len() {
            return Err(bad("an entry points outside the file"));
        }
        Ok(Self { data, at })
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.data.len()).ok_or_else(|| bad("it ends too soon"))?;
        let out = &self.data[self.at..end];
        self.at = end;
        Ok(out)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn name(&mut self) -> Result<&'a [u8]> {
        let rest = &self.data[self.at..];
        let n = rest.iter().position(|&b| b == 0).ok_or_else(|| bad("a name is not ended"))?;
        self.at += n + 1;
        Ok(&rest[..n])
    }
}

struct Folder {
    start: usize,
    blocks: u16,
    compression: u16,
}

/// Every file in the cabinet, as its name (with `\` separators, as stored)
/// and its data, in the cabinet's order. None if the cabinet uses something
/// this does not read, which the caller should hand to the cab crate.
pub fn unpack(data: &[u8]) -> Result<Option<Vec<(String, Vec<u8>)>>> {
    let mut r = Reader::new(data, 0)?;
    if r.take(4)? != b"MSCF" {
        return Err(bad("it is not a cabinet"));
    }
    r.take(12)?; // reserved, size, reserved
    let files_at = r.u32()? as usize;
    r.take(6)?; // reserved, version
    let folder_count = r.u16()?;
    let file_count = r.u16()?;
    let flags = r.u16()?;
    r.take(4)?; // set id and index
    if flags & 0x3 != 0 {
        return Ok(None); // part of a set of cabinets
    }
    let (mut folder_reserve, mut data_reserve) = (0, 0);
    if flags & 0x4 != 0 {
        let header_reserve = r.u16()? as usize;
        folder_reserve = r.u8()? as usize;
        data_reserve = r.u8()? as usize;
        r.take(header_reserve)?;
    }
    let mut folders = Vec::with_capacity(folder_count as usize);
    for _ in 0..folder_count {
        let start = r.u32()? as usize;
        let blocks = r.u16()?;
        let compression = r.u16()? & 0xF;
        r.take(folder_reserve)?;
        if compression > 1 {
            return Ok(None); // Quantum or LZX
        }
        folders.push(Folder { start, blocks, compression });
    }
    // Each folder's files, by where they start in it.
    let mut entries: Vec<Vec<(u64, u64, String)>> = folders.iter().map(|_| Vec::new()).collect();
    let mut r = Reader::new(data, files_at)?;
    for _ in 0..file_count {
        let size = r.u32()? as u64;
        let offset = r.u32()? as u64;
        let folder = r.u16()? as usize;
        r.take(4)?; // date, time
        let attributes = r.u16()?;
        let raw = r.name()?;
        // Names are UTF-8 when marked so, and otherwise in a code page;
        // OneNote writes ASCII.
        let name = if attributes & 0x80 != 0 {
            String::from_utf8_lossy(raw).into_owned()
        } else {
            raw.iter().map(|&b| b as char).collect()
        };
        let list = entries.get_mut(folder).ok_or_else(|| bad("a file names a missing folder"))?;
        list.push((offset, size, name));
    }
    let mut out = Vec::with_capacity(file_count as usize);
    let mut total = 0u64;
    for (folder, mut list) in folders.iter().zip(entries) {
        list.sort_by_key(|e| e.0);
        let need = list.iter().map(|e| e.0 + e.1).max().unwrap_or(0);
        total += need;
        if need > LIMIT || total > LIMIT {
            return Err(bad("it is too large"));
        }
        let content = read_folder(data, folder, data_reserve, need)?;
        for (offset, size, name) in list {
            let (start, end) = (offset as usize, (offset + size) as usize);
            out.push((name, content[start..end].to_vec()));
        }
    }
    Ok(Some(out))
}

/// A folder's data, decompressed, up to `need` bytes.
fn read_folder(data: &[u8], folder: &Folder, reserve: usize, need: u64) -> Result<Vec<u8>> {
    let mut r = Reader::new(data, folder.start)?;
    let mut out: Vec<u8> = Vec::with_capacity(need.min(LIMIT) as usize);
    let mut inflate = flate2::Decompress::new(false);
    for _ in 0..folder.blocks {
        if out.len() as u64 >= need {
            break;
        }
        r.take(4)?; // checksum
        let packed = r.u16()? as usize;
        let size = r.u16()? as usize;
        r.take(reserve)?;
        let block = r.take(packed)?;
        if size > WINDOW {
            return Err(bad("a block is too large"));
        }
        if folder.compression == 0 {
            if packed != size {
                return Err(bad("a stored block has the wrong size"));
            }
            out.extend_from_slice(block);
            continue;
        }
        let deflated = block.strip_prefix(b"CK").ok_or_else(|| bad("a block has no MSZIP signature"))?;
        // Each block is its own deflate stream that may refer back to the
        // last 32 KiB before it: start the stream with them as stored data.
        inflate.reset(false);
        let history = &out[out.len().saturating_sub(WINDOW)..];
        if !history.is_empty() {
            let n = history.len() as u16;
            let mut stored = Vec::with_capacity(history.len() + 5);
            stored.push(0);
            stored.extend_from_slice(&n.to_le_bytes());
            stored.extend_from_slice(&(!n).to_le_bytes());
            stored.extend_from_slice(history);
            let mut sink = Vec::with_capacity(history.len());
            inflate
                .decompress_vec(&stored, &mut sink, flate2::FlushDecompress::Sync)
                .map_err(|_| bad("a block could not be decompressed"))?;
        }
        let before = out.len();
        out.reserve(size);
        inflate
            .decompress_vec(deflated, &mut out, flate2::FlushDecompress::Finish)
            .map_err(|_| bad("a block could not be decompressed"))?;
        if out.len() - before != size {
            return Err(bad("a block has the wrong size"));
        }
    }
    if (out.len() as u64) < need {
        return Err(bad("a file runs past the end of its folder"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cabinet(files: &[(&str, Vec<u8>)], compression: cab::CompressionType) -> Vec<u8> {
        let mut builder = cab::CabinetBuilder::new();
        let folder = builder.add_folder(compression);
        for (name, _) in files {
            folder.add_file(*name);
        }
        let mut w = builder.build(std::io::Cursor::new(Vec::new())).unwrap();
        let mut i = 0;
        while let Some(mut f) = w.next_file().unwrap() {
            std::io::Write::write_all(&mut f, &files[i].1).unwrap();
            i += 1;
        }
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn reads_what_the_cab_crate_writes() {
        // Text repeats across blocks, so later blocks refer back to earlier
        // ones; the noise does not compress at all.
        let text: Vec<u8> = (0..200_000).flat_map(|i| format!("line {} ", i % 977).into_bytes()).collect();
        let mut seed = 7u32;
        let noise: Vec<u8> = (0..150_000)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                (seed >> 16) as u8
            })
            .collect();
        let files = vec![
            ("Open Notebook.onetoc2", b"toc".to_vec()),
            ("Work\\Section.one", text.clone()),
            ("empty.one", vec![]),
            ("Home.one", noise.clone()),
        ];
        for compression in [cab::CompressionType::MsZip, cab::CompressionType::None] {
            let got = unpack(&cabinet(&files, compression)).unwrap().unwrap();
            assert_eq!(got.len(), files.len());
            for ((name, data), (want_name, want)) in got.iter().zip(&files) {
                assert_eq!(name, want_name);
                assert!(data == want, "{name} differs");
            }
        }
    }

    #[test]
    fn damaged_cabinets_are_errors() {
        let good = cabinet(&[("a.one", vec![1; 100_000])], cab::CompressionType::MsZip);
        assert!(unpack(b"not a cabinet").is_err());
        for cut in [10, 40, good.len() / 2, good.len() - 1] {
            assert!(unpack(&good[..cut]).is_err(), "cut at {cut}");
        }
        let mut flipped = good.clone();
        let n = flipped.len();
        flipped[n - n / 4] ^= 0xFF;
        let _ = unpack(&flipped); // an error or wrong data, but no panic
    }
}
