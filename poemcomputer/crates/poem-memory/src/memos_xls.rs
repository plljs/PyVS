//! Small, bounded BIFF8 reader for legacy `.xls` workbooks.
//!
//! MarkItDown delegates these files to an Excel parser.  This implementation
//! intentionally reads the text-bearing BIFF records directly, avoiding a
//! heavyweight office runtime while preserving worksheet/cell order.
use std::io::{Cursor, Read};

const MAX_STREAM: usize = 10 * 1024 * 1024;

pub fn extract(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() > MAX_STREAM {
        return Err("XLS input exceeds 10 MiB".into());
    }
    let mut cfb = cfb::CompoundFile::open(Cursor::new(bytes.to_vec()))
        .map_err(|_| "invalid XLS compound file")?;
    let mut stream = if cfb.is_stream("Workbook") {
        cfb.open_stream("Workbook")
    } else {
        cfb.open_stream("Book")
    }
    .map_err(|_| "XLS workbook stream missing")?;
    let mut data = Vec::new();
    stream
        .read_to_end(&mut data)
        .map_err(|_| "XLS workbook read failed")?;
    if data.len() > MAX_STREAM {
        return Err("XLS workbook exceeds 10 MiB".into());
    }
    parse_biff(&data)
}

fn parse_biff(data: &[u8]) -> Result<String, String> {
    let mut sst: Vec<String> = Vec::new();
    let mut cells: Vec<(u32, u16, String)> = Vec::new();
    let mut pos = 0usize;
    while pos + 4 <= data.len() {
        let kind = u16::from_le_bytes([data[pos], data[pos + 1]]);
        let len = u16::from_le_bytes([data[pos + 2], data[pos + 3]]) as usize;
        pos += 4;
        if pos + len > data.len() {
            return Err("truncated XLS BIFF record".into());
        }
        let p = &data[pos..pos + len];
        match kind {
            0x00fc => {
                // SST is a logical record stream. CONTINUE records belong to
                // it only while they immediately follow the SST record.
                let mut parts = vec![p];
                let mut next = pos + len;
                while next + 4 <= data.len()
                    && u16::from_le_bytes([data[next], data[next + 1]]) == 0x003c
                {
                    let continue_len =
                        u16::from_le_bytes([data[next + 2], data[next + 3]]) as usize;
                    if next + 4 + continue_len > data.len() {
                        return Err("truncated XLS BIFF record".into());
                    }
                    parts.push(&data[next + 4..next + 4 + continue_len]);
                    next += 4 + continue_len;
                }
                parse_sst_parts(&parts, &mut sst)?;
                pos = next;
                continue;
            }
            0x00fd if p.len() >= 10 => {
                let row = u16::from_le_bytes([p[0], p[1]]);
                let col = u16::from_le_bytes([p[2], p[3]]);
                let ix = u32::from_le_bytes([p[6], p[7], p[8], p[9]]) as usize;
                if let Some(v) = sst.get(ix) {
                    cells.push((row as u32, col, v.clone()));
                }
            }
            0x0204 if p.len() >= 8 => {
                // LABEL (BIFF5/7)
                let row = u16::from_le_bytes([p[0], p[1]]);
                let col = u16::from_le_bytes([p[2], p[3]]);
                let n = u16::from_le_bytes([p[6], p[7]]) as usize;
                if 8 + n <= p.len() {
                    cells.push((
                        row as u32,
                        col,
                        String::from_utf8_lossy(&p[8..8 + n]).into(),
                    ));
                }
            }
            _ => {}
        }
        pos += len;
    }
    cells.sort_by_key(|(r, c, _)| (*r, *c));
    let out = cells
        .into_iter()
        .map(|(_, _, v)| v)
        .collect::<Vec<_>>()
        .join("\n");
    if out.is_empty() {
        return Err("XLS workbook contains no text".into());
    }
    Ok(out)
}

/// Cursor over the payloads of an SST and its CONTINUE records. Ordinary
/// fields may span records without decoration; character data has a one-byte
/// compression flag at the start of each continuation record.
struct SstCursor<'a> {
    parts: &'a [&'a [u8]],
    part: usize,
    offset: usize,
}

impl<'a> SstCursor<'a> {
    fn new(parts: &'a [&'a [u8]]) -> Self {
        Self {
            parts,
            part: 0,
            offset: 0,
        }
    }

    fn normalize(&mut self) {
        while self.part < self.parts.len() && self.offset == self.parts[self.part].len() {
            self.part += 1;
            self.offset = 0;
        }
    }

    fn read_byte(&mut self) -> Option<u8> {
        self.normalize();
        let byte = *self.parts.get(self.part)?.get(self.offset)?;
        self.offset += 1;
        Some(byte)
    }

    fn read_u16(&mut self) -> Result<u16, String> {
        let lo = self.read_byte().ok_or("truncated XLS shared strings")?;
        let hi = self.read_byte().ok_or("truncated XLS shared strings")?;
        Ok(u16::from_le_bytes([lo, hi]))
    }

    fn read_u32(&mut self) -> Result<u32, String> {
        let mut bytes = [0; 4];
        for byte in &mut bytes {
            *byte = self.read_byte().ok_or("truncated XLS shared strings")?;
        }
        Ok(u32::from_le_bytes(bytes))
    }

    fn read_raw(&mut self, len: usize) -> Result<Vec<u8>, String> {
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            out.push(self.read_byte().ok_or("truncated XLS shared strings")?);
        }
        Ok(out)
    }

    fn read_chars(&mut self, count: usize, mut wide: bool) -> Result<String, String> {
        let mut units = Vec::<u16>::with_capacity(count);
        let mut remaining = count;
        let mut pending_wide_byte = None;
        while remaining > 0 {
            self.normalize();
            if self.part >= self.parts.len() {
                return Err("truncated XLS shared string characters".into());
            }
            // In BIFF8, a CONTINUE segment entered during character data starts
            // with a fresh compression flag. It may switch encoding mid-string.
            if self.offset == 0 && self.part > 0 {
                let flag = self.read_byte().ok_or("invalid XLS continuation")?;
                wide = flag & 1 != 0;
                continue;
            }
            if wide {
                let lo = match pending_wide_byte.take() {
                    Some(byte) => byte,
                    None => self.read_byte().ok_or("truncated XLS string")?,
                };
                self.normalize();
                if self.part < self.parts.len() && self.offset == 0 && self.part > 0 {
                    let flag = self.read_byte().ok_or("invalid XLS continuation")?;
                    wide = flag & 1 != 0;
                    if !wide {
                        // The dangling low byte still completes the prior wide
                        // character; the continuation flag governs the next one.
                        units.push(lo as u16);
                        remaining -= 1;
                    } else {
                        pending_wide_byte = Some(lo);
                    }
                    continue;
                }
                if wide {
                    let hi = self.read_byte().ok_or("truncated XLS UTF-16 string")?;
                    units.push(u16::from_le_bytes([lo, hi]));
                } else {
                    units.push(lo as u16);
                }
            } else {
                units.push(self.read_byte().ok_or("truncated XLS string")? as u16);
            }
            remaining -= 1;
        }
        Ok(String::from_utf16_lossy(&units))
    }
}

fn parse_sst_parts(parts: &[&[u8]], out: &mut Vec<String>) -> Result<(), String> {
    let mut cursor = SstCursor::new(parts);
    if parts.iter().map(|p| p.len()).sum::<usize>() < 8 {
        return Err("invalid XLS shared strings".into());
    }
    let _total_count = cursor.read_u32()?;
    let unique_count = cursor.read_u32()? as usize;
    // The unique count is an untrusted file field; the 10 MiB stream bound
    // keeps this allocation and loop bounded as well.
    if unique_count > 1_000_000 {
        return Err("XLS shared string count is unreasonable".into());
    }
    for _ in 0..unique_count {
        let cch = cursor.read_u16()? as usize;
        let flags = cursor.read_byte().ok_or("invalid XLS shared string")?;
        let text = cursor.read_chars(cch, flags & 1 != 0)?;
        out.push(text);
        if flags & 8 != 0 {
            let runs = cursor.read_u16()? as usize;
            let bytes = runs.checked_mul(4).ok_or("XLS rich string too large")?;
            cursor.read_raw(bytes)?;
        }
        if flags & 4 != 0 {
            let bytes = cursor.read_u32()? as usize;
            cursor.read_raw(bytes)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::parse_biff;
    #[test]
    fn extracts_shared_string_cell() {
        let mut sst = vec![0xfc, 0, 12, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, b'H']; // SST + "H"
        sst.extend([0xfd, 0, 10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        // Restore the BIFF cell record: row=0, col=0, XF=0, SST index=0.
        let n = sst.len();
        sst[n - 8..n].copy_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(parse_biff(&sst).unwrap(), "H");
    }
}
