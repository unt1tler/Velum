use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

const DEFAULT_MAX_INFLATE_BYTES: usize = 8 * 1024 * 1024;
const OFFICE_XML_MAX_BYTES: usize = 8 * 1024 * 1024;

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
const CL_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    bit_buf: u32,
    bit_cnt: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            bit_buf: 0,
            bit_cnt: 0,
        }
    }

    fn ensure(&mut self, n: u8) -> Result<(), String> {
        while self.bit_cnt < n {
            if self.pos >= self.data.len() {
                return Err("Unexpected end of deflate stream".to_string());
            }
            self.bit_buf |= (self.data[self.pos] as u32) << self.bit_cnt;
            self.bit_cnt += 8;
            self.pos += 1;
        }
        Ok(())
    }

    #[inline]
    fn read_bits(&mut self, n: u8) -> Result<u32, String> {
        if n == 0 {
            return Ok(0);
        }
        self.ensure(n)?;
        let val = self.bit_buf & ((1u32 << n) - 1);
        self.bit_buf >>= n;
        self.bit_cnt -= n;
        Ok(val)
    }

    #[inline]
    fn read_bit(&mut self) -> Result<u32, String> {
        self.read_bits(1)
    }

    fn align_byte(&mut self) {
        let drop = self.bit_cnt & 7;
        self.bit_buf >>= drop;
        self.bit_cnt -= drop;
    }

    fn read_u16_le(&mut self) -> Result<u16, String> {
        let lo = self.read_bits(8)? as u16;
        let hi = self.read_bits(8)? as u16;
        Ok(lo | (hi << 8))
    }

    fn read_exact_into(&mut self, len: usize, out: &mut Vec<u8>) -> Result<(), String> {
        let mut remaining = len;
        while remaining > 0 && self.bit_cnt >= 8 {
            out.push((self.bit_buf & 0xFF) as u8);
            self.bit_buf >>= 8;
            self.bit_cnt -= 8;
            remaining -= 1;
        }
        if remaining > 0 {
            let end = self
                .pos
                .checked_add(remaining)
                .filter(|&e| e <= self.data.len())
                .ok_or_else(|| "Truncated stored deflate block".to_string())?;
            out.extend_from_slice(&self.data[self.pos..end]);
            self.pos = end;
        }
        Ok(())
    }
}

struct HuffmanTree {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl HuffmanTree {
    fn from_lengths(lengths: &[u8]) -> Result<Self, String> {
        let mut counts = [0u16; 16];
        for &l in lengths {
            if l > 15 {
                return Err("Huffman code length exceeds 15 bits".to_string());
            }
            counts[l as usize] += 1;
        }
        counts[0] = 0;

        let mut left: i32 = 1;
        for len in 1..=15 {
            left <<= 1;
            left -= counts[len] as i32;
            if left < 0 {
                return Err("Oversubscribed Huffman tree".to_string());
            }
        }

        let mut offsets = [0u16; 16];
        for len in 1..15 {
            offsets[len + 1] = offsets[len] + counts[len];
        }
        let total = (offsets[15] + counts[15]) as usize;
        let mut symbols = vec![0u16; total];
        for (sym, &l) in lengths.iter().enumerate() {
            if l > 0 {
                let idx = offsets[l as usize] as usize;
                offsets[l as usize] += 1;
                symbols[idx] = sym as u16;
            }
        }

        Ok(Self { counts, symbols })
    }

    fn decode(&self, reader: &mut BitReader<'_>) -> Result<u16, String> {
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: usize = 0;
        for len in 1..=15 {
            code |= reader.read_bit()? as i32;
            let count = self.counts[len] as i32;
            if code - count < first {
                return Ok(self.symbols[index + (code - first) as usize]);
            }
            index += count as usize;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        Err("Invalid Huffman code".to_string())
    }
}

fn build_fixed_trees() -> Result<(HuffmanTree, HuffmanTree), String> {
    let mut lit_lens = [0u8; 288];
    lit_lens[..144].fill(8);
    lit_lens[144..256].fill(9);
    lit_lens[256..280].fill(7);
    lit_lens[280..288].fill(8);
    let dist_lens = [5u8; 32];
    Ok((
        HuffmanTree::from_lengths(&lit_lens)?,
        HuffmanTree::from_lengths(&dist_lens)?,
    ))
}

fn build_dynamic_trees(reader: &mut BitReader<'_>) -> Result<(HuffmanTree, HuffmanTree), String> {
    let hlit = reader.read_bits(5)? as usize + 257;
    let hdist = reader.read_bits(5)? as usize + 1;
    let hclen = reader.read_bits(4)? as usize + 4;
    if hlit > 286 || hdist > 30 {
        return Err("Invalid dynamic Huffman table header".to_string());
    }

    let mut cl_lens = [0u8; 19];
    for i in 0..hclen {
        cl_lens[CL_ORDER[i]] = reader.read_bits(3)? as u8;
    }
    let cl_tree = HuffmanTree::from_lengths(&cl_lens)?;

    let total = hlit + hdist;
    let mut lengths = Vec::with_capacity(total);
    while lengths.len() < total {
        let sym = cl_tree.decode(reader)?;
        match sym {
            0..=15 => lengths.push(sym as u8),
            16 => {
                let prev = *lengths
                    .last()
                    .ok_or_else(|| "Invalid repeat code at start of Huffman table".to_string())?;
                let repeat = reader.read_bits(2)? as usize + 3;
                if lengths.len() + repeat > total {
                    return Err("Huffman code lengths exceed declared count".to_string());
                }
                lengths.resize(lengths.len() + repeat, prev);
            }
            17 => {
                let repeat = reader.read_bits(3)? as usize + 3;
                if lengths.len() + repeat > total {
                    return Err("Huffman code lengths exceed declared count".to_string());
                }
                lengths.resize(lengths.len() + repeat, 0);
            }
            18 => {
                let repeat = reader.read_bits(7)? as usize + 11;
                if lengths.len() + repeat > total {
                    return Err("Huffman code lengths exceed declared count".to_string());
                }
                lengths.resize(lengths.len() + repeat, 0);
            }
            _ => return Err("Invalid code length symbol".to_string()),
        }
    }

    if lengths[256] == 0 {
        return Err("Missing end-of-block symbol in literal tree".to_string());
    }
    let lit_tree = HuffmanTree::from_lengths(&lengths[..hlit])?;
    let dist_tree = HuffmanTree::from_lengths(&lengths[hlit..])?;
    Ok((lit_tree, dist_tree))
}

pub fn inflate_raw(compressed: &[u8]) -> Result<Vec<u8>, String> {
    inflate_raw_limit(compressed, DEFAULT_MAX_INFLATE_BYTES)
}

pub fn inflate_raw_limit(compressed: &[u8], max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut reader = BitReader::new(compressed);
    let mut out = Vec::new();

    loop {
        let bfinal = reader.read_bit()?;
        let btype = reader.read_bits(2)?;
        match btype {
            0 => {
                reader.align_byte();
                let len = reader.read_u16_le()?;
                let nlen = reader.read_u16_le()?;
                if (len ^ 0xFFFF) != nlen {
                    return Err("Invalid stored block length".to_string());
                }
                let ulen = len as usize;
                if out.len().saturating_add(ulen) > max_bytes {
                    return Err("Inflated output exceeds size limit".to_string());
                }
                reader.read_exact_into(ulen, &mut out)?;
            }
            1 | 2 => {
                let (lit_tree, dist_tree) = if btype == 1 {
                    build_fixed_trees()?
                } else {
                    build_dynamic_trees(&mut reader)?
                };
                loop {
                    let sym = lit_tree.decode(&mut reader)?;
                    if sym < 256 {
                        if out.len().saturating_add(1) > max_bytes {
                            return Err("Inflated output exceeds size limit".to_string());
                        }
                        out.push(sym as u8);
                    } else if sym == 256 {
                        break;
                    } else if sym <= 285 {
                        let l_idx = (sym - 257) as usize;
                        let length =
                            LEN_BASE[l_idx] as usize + reader.read_bits(LEN_EXTRA[l_idx])? as usize;
                        let d_sym = dist_tree.decode(&mut reader)? as usize;
                        if d_sym >= 30 {
                            return Err("Invalid deflate distance symbol".to_string());
                        }
                        let dist =
                            DIST_BASE[d_sym] as usize + reader.read_bits(DIST_EXTRA[d_sym])? as usize;
                        if dist == 0 || dist > out.len() {
                            return Err("Invalid deflate backreference distance".to_string());
                        }
                        if out.len().saturating_add(length) > max_bytes {
                            return Err("Inflated output exceeds size limit".to_string());
                        }
                        out.reserve(length);
                        for _ in 0..length {
                            let b = out[out.len() - dist];
                            out.push(b);
                        }
                    } else {
                        return Err("Invalid deflate literal/length symbol".to_string());
                    }
                }
            }
            _ => return Err("Reserved deflate block type".to_string()),
        }
        if bfinal == 1 {
            break;
        }
    }

    Ok(out)
}

fn normalize_zip_entry_name(name: &str) -> String {
    name.replace('\\', "/").trim_start_matches('/').to_string()
}

pub fn read_zip_entry_bytes(
    zip_path: &Path,
    target_name_ci: &str,
    max_bytes: usize,
) -> Option<Vec<u8>> {
    let mut file = File::open(zip_path).ok()?;
    let len = file.metadata().ok()?.len();
    if len < 22 || max_bytes == 0 {
        return None;
    }

    let tail_len = len.min(65_557) as usize;
    file.seek(SeekFrom::End(-(tail_len as i64))).ok()?;
    let mut tail = vec![0u8; tail_len];
    file.read_exact(&mut tail).ok()?;

    let mut eocd_pos = None;
    for i in (0..=tail_len.saturating_sub(22)).rev() {
        if tail[i..i + 4] == [0x50, 0x4b, 0x05, 0x06] {
            let comment_len = u16::from_le_bytes([tail[i + 20], tail[i + 21]]) as usize;
            if i + 22 + comment_len == tail_len {
                eocd_pos = Some(i);
                break;
            }
        }
    }
    let eocd = eocd_pos?;
    let mut total_entries = u16::from_le_bytes([tail[eocd + 10], tail[eocd + 11]]) as u64;
    let mut cd_size =
        u32::from_le_bytes([tail[eocd + 12], tail[eocd + 13], tail[eocd + 14], tail[eocd + 15]])
            as u64;
    let mut cd_offset =
        u32::from_le_bytes([tail[eocd + 16], tail[eocd + 17], tail[eocd + 18], tail[eocd + 19]])
            as u64;

    if eocd >= 20
        && (total_entries == 0xFFFF || cd_size == 0xFFFF_FFFF || cd_offset == 0xFFFF_FFFF)
        && tail[eocd - 20..eocd - 16] == [0x50, 0x4b, 0x06, 0x07]
    {
        let loc = eocd - 20;
        let z64_off = u64::from_le_bytes(tail[loc + 8..loc + 16].try_into().ok()?);
        if z64_off.saturating_add(56) <= len {
            file.seek(SeekFrom::Start(z64_off)).ok()?;
            let mut z64 = [0u8; 56];
            file.read_exact(&mut z64).ok()?;
            if z64[0..4] == [0x50, 0x4b, 0x06, 0x06] {
                total_entries = u64::from_le_bytes(z64[32..40].try_into().ok()?);
                cd_size = u64::from_le_bytes(z64[40..48].try_into().ok()?);
                cd_offset = u64::from_le_bytes(z64[48..56].try_into().ok()?);
            }
        }
    }

    if cd_offset.saturating_add(cd_size) > len {
        return None;
    }

    let target_norm = normalize_zip_entry_name(target_name_ci);
    let cd_end = cd_offset + cd_size;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    reader.seek(SeekFrom::Start(cd_offset)).ok()?;

    let mut cur = cd_offset;
    let mut count = 0u64;
    let mut hdr = [0u8; 46];
    let mut var_buf = Vec::new();

    while cur + 46 <= cd_end && count < total_entries {
        reader.read_exact(&mut hdr).ok()?;
        if hdr[0..4] != [0x50, 0x4b, 0x01, 0x02] {
            break;
        }
        let flags = u16::from_le_bytes([hdr[8], hdr[9]]);
        let method = u16::from_le_bytes([hdr[10], hdr[11]]);
        let mut comp_size = u32::from_le_bytes([hdr[20], hdr[21], hdr[22], hdr[23]]) as u64;
        let mut uncomp_size = u32::from_le_bytes([hdr[24], hdr[25], hdr[26], hdr[27]]) as u64;
        let name_len = u16::from_le_bytes([hdr[28], hdr[29]]) as usize;
        let extra_len = u16::from_le_bytes([hdr[30], hdr[31]]) as usize;
        let comment_len = u16::from_le_bytes([hdr[32], hdr[33]]) as usize;
        let mut local_off = u32::from_le_bytes([hdr[42], hdr[43], hdr[44], hdr[45]]) as u64;

        let next_pos = cur
            .saturating_add(46)
            .saturating_add(name_len as u64)
            .saturating_add(extra_len as u64)
            .saturating_add(comment_len as u64);
        if next_pos > cd_end {
            break;
        }

        var_buf.resize(name_len + extra_len, 0);
        if !var_buf.is_empty() {
            reader.read_exact(&mut var_buf).ok()?;
        }
        if comment_len > 0 {
            reader.seek(SeekFrom::Current(comment_len as i64)).ok()?;
        }

        let raw_name = String::from_utf8_lossy(&var_buf[..name_len]);
        let norm_name = normalize_zip_entry_name(&raw_name);
        if norm_name.eq_ignore_ascii_case(&target_norm) {
            if (flags & 1) != 0 || (method != 0 && method != 8) {
                return None;
            }
            if extra_len >= 4
                && (uncomp_size == 0xFFFF_FFFF
                    || comp_size == 0xFFFF_FFFF
                    || local_off == 0xFFFF_FFFF)
            {
                let extra = &var_buf[name_len..name_len + extra_len];
                let mut ep = 0usize;
                while ep + 4 <= extra.len() {
                    let tag = u16::from_le_bytes([extra[ep], extra[ep + 1]]);
                    let sz = u16::from_le_bytes([extra[ep + 2], extra[ep + 3]]) as usize;
                    ep += 4;
                    if ep + sz > extra.len() {
                        break;
                    }
                    if tag == 0x0001 {
                        let mut zpos = ep;
                        if uncomp_size == 0xFFFF_FFFF && zpos + 8 <= ep + sz {
                            uncomp_size = u64::from_le_bytes(extra[zpos..zpos + 8].try_into().ok()?);
                            zpos += 8;
                        }
                        if comp_size == 0xFFFF_FFFF && zpos + 8 <= ep + sz {
                            comp_size = u64::from_le_bytes(extra[zpos..zpos + 8].try_into().ok()?);
                            zpos += 8;
                        }
                        if local_off == 0xFFFF_FFFF && zpos + 8 <= ep + sz {
                            local_off = u64::from_le_bytes(extra[zpos..zpos + 8].try_into().ok()?);
                        }
                        break;
                    }
                    ep += sz;
                }
            }

            let max_comp = (max_bytes as u64).saturating_mul(4).max(16 * 1024 * 1024);
            if uncomp_size > max_bytes as u64 || comp_size > max_comp {
                return None;
            }
            if local_off.saturating_add(30) > len {
                return None;
            }

            reader.seek(SeekFrom::Start(local_off)).ok()?;
            let mut lhdr = [0u8; 30];
            reader.read_exact(&mut lhdr).ok()?;
            if lhdr[0..4] != [0x50, 0x4b, 0x03, 0x04] {
                return None;
            }
            let l_name_len = u16::from_le_bytes([lhdr[26], lhdr[27]]) as u64;
            let l_extra_len = u16::from_le_bytes([lhdr[28], lhdr[29]]) as u64;
            let data_off = local_off
                .saturating_add(30)
                .saturating_add(l_name_len)
                .saturating_add(l_extra_len);
            if data_off.saturating_add(comp_size) > len {
                return None;
            }
            reader
                .seek(SeekFrom::Current((l_name_len + l_extra_len) as i64))
                .ok()?;
            let mut payload = vec![0u8; comp_size as usize];
            reader.read_exact(&mut payload).ok()?;

            return match method {
                0 => {
                    if payload.len() <= max_bytes {
                        Some(payload)
                    } else {
                        None
                    }
                }
                8 => inflate_raw_limit(&payload, max_bytes).ok(),
                _ => None,
            };
        }

        cur = next_pos;
        count += 1;
    }

    None
}

fn decode_xml_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';') {
            let ent = &after[..semi];
            let decoded = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32)
                }
                _ if ent.starts_with('#') => ent[1..].parse::<u32>().ok().and_then(char::from_u32),
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn xml_tag_name(raw_tag: &str) -> &str {
    let trimmed = raw_tag.trim().trim_end_matches('/').trim();
    trimmed
        .split(|c: char| c.is_ascii_whitespace())
        .next()
        .unwrap_or("")
}

fn xml_attr_value(raw_tag: &str, attr_name: &str) -> Option<String> {
    let mut rest = raw_tag;
    while let Some(eq) = rest.find('=') {
        let before = rest[..eq].trim_end();
        let name = before
            .rsplit(|c: char| c.is_ascii_whitespace())
            .next()
            .unwrap_or("");
        let after = rest[eq + 1..].trim_start();
        let quote = after.chars().next()?;
        if quote != '"' && quote != '\'' {
            rest = after;
            continue;
        }
        let val_start = &after[quote.len_utf8()..];
        let val_end = val_start.find(quote)?;
        let val = &val_start[..val_end];
        if name == attr_name {
            return Some(decode_xml_entities(val));
        }
        rest = &val_start[val_end + quote.len_utf8()..];
    }
    None
}

fn parse_docx_xml(xml: &str, max_chars: usize) -> Option<String> {
    if max_chars == 0 {
        return None;
    }
    let mut out = String::new();
    let mut char_count = 0usize;
    let mut in_text = false;
    let mut rest = xml;

    let push_str_capped = |dst: &mut String, count: &mut usize, s: &str| -> bool {
        for ch in s.chars() {
            if *count >= max_chars {
                return false;
            }
            dst.push(ch);
            *count += 1;
        }
        true
    };

    while !rest.is_empty() && char_count < max_chars {
        if let Some(lt) = rest.find('<') {
            if in_text && lt > 0 {
                let decoded = decode_xml_entities(&rest[..lt]);
                if !push_str_capped(&mut out, &mut char_count, &decoded) {
                    break;
                }
            }
            let after_lt = &rest[lt + 1..];
            let Some(gt) = after_lt.find('>') else {
                break;
            };
            let tag_raw = &after_lt[..gt];
            let self_closing = tag_raw.trim_end().ends_with('/');
            let name = xml_tag_name(tag_raw);
            let local = name.rsplit(':').next().unwrap_or(name);
            if name.starts_with('/') {
                let close_local = name.trim_start_matches('/').rsplit(':').next().unwrap_or("");
                match close_local {
                    "t" => in_text = false,
                    "p" | "tr" => {
                        if !out.is_empty() && !out.ends_with('\n') {
                            let _ = push_str_capped(&mut out, &mut char_count, "\n");
                        }
                    }
                    "tc" => {
                        if !out.is_empty() && !out.ends_with('\n') && !out.ends_with('\t') {
                            let _ = push_str_capped(&mut out, &mut char_count, "\t");
                        }
                    }
                    _ => {}
                }
            } else {
                match local {
                    "t" if !self_closing => in_text = true,
                    "tab" => {
                        let _ = push_str_capped(&mut out, &mut char_count, "\t");
                    }
                    "br" | "cr" => {
                        let _ = push_str_capped(&mut out, &mut char_count, "\n");
                    }
                    _ => {}
                }
            }
            rest = &after_lt[gt + 1..];
        } else {
            if in_text {
                let decoded = decode_xml_entities(rest);
                let _ = push_str_capped(&mut out, &mut char_count, &decoded);
            }
            break;
        }
    }

    let trimmed = out.trim_end();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub fn extract_docx_text(path: &Path, max_chars: usize) -> Option<String> {
    let xml_bytes = read_zip_entry_bytes(path, "word/document.xml", OFFICE_XML_MAX_BYTES)?;
    let xml = String::from_utf8_lossy(&xml_bytes);
    parse_docx_xml(&xml, max_chars)
}

fn parse_shared_strings_xml(xml: &str) -> Vec<String> {
    let mut strings = Vec::new();
    let mut rest = xml;
    let mut in_si = false;
    let mut in_t = false;
    let mut rph_depth = 0usize;
    let mut cur = String::new();

    while !rest.is_empty() {
        if let Some(lt) = rest.find('<') {
            if in_si && in_t && rph_depth == 0 && lt > 0 {
                cur.push_str(&decode_xml_entities(&rest[..lt]));
            }
            let after_lt = &rest[lt + 1..];
            let Some(gt) = after_lt.find('>') else {
                break;
            };
            let tag_raw = &after_lt[..gt];
            let self_closing = tag_raw.trim_end().ends_with('/');
            let name = xml_tag_name(tag_raw);
            if name.starts_with('/') {
                let close_local = name.trim_start_matches('/').rsplit(':').next().unwrap_or("");
                match close_local {
                    "si" => {
                        if in_si {
                            strings.push(std::mem::take(&mut cur));
                            in_si = false;
                            in_t = false;
                            rph_depth = 0;
                        }
                    }
                    "t" => in_t = false,
                    "rPh" => rph_depth = rph_depth.saturating_sub(1),
                    _ => {}
                }
            } else {
                let local = name.rsplit(':').next().unwrap_or(name);
                match local {
                    "si" if !self_closing => {
                        in_si = true;
                        cur.clear();
                    }
                    "si" => strings.push(String::new()),
                    "rPh" if !self_closing => rph_depth += 1,
                    "t" if in_si && rph_depth == 0 && !self_closing => in_t = true,
                    _ => {}
                }
            }
            rest = &after_lt[gt + 1..];
        } else {
            break;
        }
    }
    strings
}

fn col_ref_to_index(cell_ref: &str) -> Option<usize> {
    let mut col = 0usize;
    let mut any = false;
    for b in cell_ref.bytes() {
        if b.is_ascii_alphabetic() {
            let up = b.to_ascii_uppercase();
            col = col.checked_mul(26)?.checked_add((up - b'A') as usize + 1)?;
            any = true;
        } else {
            break;
        }
    }
    if any { Some(col - 1) } else { None }
}

fn parse_sheet1_xml(xml: &str, shared_strings: &[String], max_rows: usize) -> Option<String> {
    if max_rows == 0 {
        return None;
    }
    let mut rows_out: Vec<String> = Vec::new();
    let mut rest = xml;
    let mut in_row = false;
    let mut in_cell = false;
    let mut in_val = false;
    let mut in_is = false;
    let mut in_is_t = false;
    let mut cell_type = String::new();
    let mut cell_col: Option<usize> = None;
    let mut cell_buf = String::new();
    let mut row_cells: Vec<String> = Vec::new();

    let flush_row = |cells: &mut Vec<String>, out: &mut Vec<String>| {
        while cells.last().is_some_and(|s| s.is_empty()) {
            cells.pop();
        }
        if !cells.is_empty() {
            out.push(cells.join("\t"));
        }
        cells.clear();
    };

    while !rest.is_empty() && rows_out.len() < max_rows {
        if let Some(lt) = rest.find('<') {
            if in_cell && (in_val || (in_is && in_is_t)) && lt > 0 {
                cell_buf.push_str(&decode_xml_entities(&rest[..lt]));
            }
            let after_lt = &rest[lt + 1..];
            let Some(gt) = after_lt.find('>') else {
                break;
            };
            let tag_raw = &after_lt[..gt];
            let self_closing = tag_raw.trim_end().ends_with('/');
            let name = xml_tag_name(tag_raw);
            if name.starts_with('/') {
                let close_local = name.trim_start_matches('/').rsplit(':').next().unwrap_or("");
                match close_local {
                    "row" => {
                        if in_row {
                            flush_row(&mut row_cells, &mut rows_out);
                            in_row = false;
                        }
                    }
                    "c" => {
                        if in_cell {
                            let val = if cell_type == "s" {
                                cell_buf
                                    .trim()
                                    .parse::<usize>()
                                    .ok()
                                    .and_then(|idx| shared_strings.get(idx).cloned())
                                    .unwrap_or_default()
                            } else if cell_type == "b" {
                                match cell_buf.trim() {
                                    "1" => "TRUE".to_string(),
                                    "0" => "FALSE".to_string(),
                                    other => other.to_string(),
                                }
                            } else {
                                cell_buf.replace(['\r', '\n', '\t'], " ")
                            };
                            let val = val.replace(['\r', '\n', '\t'], " ");
                            let col = cell_col.unwrap_or(row_cells.len());
                            if col < 512 {
                                if row_cells.len() <= col {
                                    row_cells.resize(col + 1, String::new());
                                }
                                row_cells[col] = val;
                            }
                            in_cell = false;
                            in_val = false;
                            in_is = false;
                            in_is_t = false;
                            cell_buf.clear();
                        }
                    }
                    "v" => in_val = false,
                    "is" => in_is = false,
                    "t" => in_is_t = false,
                    _ => {}
                }
            } else {
                let local = name.rsplit(':').next().unwrap_or(name);
                match local {
                    "row" if !self_closing => {
                        in_row = true;
                        row_cells.clear();
                    }
                    "c" if in_row && !self_closing => {
                        in_cell = true;
                        in_val = false;
                        in_is = false;
                        in_is_t = false;
                        cell_buf.clear();
                        cell_type = xml_attr_value(tag_raw, "t").unwrap_or_default();
                        cell_col = xml_attr_value(tag_raw, "r").and_then(|r| col_ref_to_index(&r));
                    }
                    "v" if in_cell && !self_closing => in_val = true,
                    "is" if in_cell && !self_closing => in_is = true,
                    "t" if in_cell && in_is && !self_closing => in_is_t = true,
                    _ => {}
                }
            }
            rest = &after_lt[gt + 1..];
        } else {
            break;
        }
    }

    if rows_out.is_empty() {
        None
    } else {
        Some(rows_out.join("\n"))
    }
}

pub fn extract_xlsx_text(path: &Path, max_rows: usize) -> Option<String> {
    let shared_strings = read_zip_entry_bytes(path, "xl/sharedStrings.xml", OFFICE_XML_MAX_BYTES)
        .map(|b| parse_shared_strings_xml(&String::from_utf8_lossy(&b)))
        .unwrap_or_default();
    let sheet_bytes = read_zip_entry_bytes(path, "xl/worksheets/sheet1.xml", OFFICE_XML_MAX_BYTES)?;
    let sheet_xml = String::from_utf8_lossy(&sheet_bytes);
    parse_sheet1_xml(&sheet_xml, &shared_strings, max_rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_stored_deflate_block(data: &[u8]) -> Vec<u8> {
        let len = data.len() as u16;
        let nlen = !len;
        let mut out = Vec::with_capacity(5 + data.len());
        out.push(0x01);
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&nlen.to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    fn build_minimal_zip(entries: &[(&str, u16, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();

        for (name, method, payload) in entries {
            let local_off = out.len() as u32;
            let nb = name.as_bytes();
            let comp_data: Vec<u8> = match *method {
                0 => payload.to_vec(),
                _ => payload.to_vec(),
            };
            let comp_len = comp_data.len() as u32;

            out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&comp_len.to_le_bytes());
            out.extend_from_slice(&comp_len.to_le_bytes());
            out.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(nb);
            out.extend_from_slice(&comp_data);

            cd.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&method.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&comp_len.to_le_bytes());
            cd.extend_from_slice(&comp_len.to_le_bytes());
            cd.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&local_off.to_le_bytes());
            cd.extend_from_slice(nb);
        }

        let cd_off = out.len() as u32;
        let cd_len = cd.len() as u32;
        out.extend_from_slice(&cd);

        out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_len.to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn inflates_stored_fixed_and_dynamic_blocks() {
        let raw = b"Stored RFC 1951 payload!";
        let stored = make_stored_deflate_block(raw);
        assert_eq!(inflate_raw(&stored).unwrap(), raw);

        let fixed_bytes: [u8; 49] = [
            0xf3, 0x48, 0xcd, 0xc9, 0xc9, 0x57, 0x08, 0x4b, 0xcd, 0x29, 0xcd, 0x55, 0x54, 0xf0,
            0xc0, 0xc9, 0x71, 0x49, 0x4d, 0xcb, 0x49, 0x2c, 0x49, 0x55, 0x28, 0x49, 0x2d, 0x2e,
            0x51, 0x28, 0x4b, 0x4d, 0x2e, 0xc9, 0x2f, 0x52, 0x30, 0x34, 0x32, 0x36, 0x31, 0x35,
            0x33, 0xb7, 0xb0, 0x34, 0xd0, 0x03, 0x00,
        ];
        assert_eq!(
            inflate_raw(&fixed_bytes).unwrap(),
            b"Hello Velum! Hello Velum! Hello Velum! Deflate test vector 1234567890."
        );

        let dynamic_bytes: [u8; 226] = [
            0xed, 0x90, 0xc9, 0x52, 0xc2, 0x40, 0x14, 0x45, 0x7f, 0xe5, 0xc9, 0x07, 0x18, 0x40,
            0x1c, 0x2b, 0x42, 0x01, 0x0e, 0x51, 0x41, 0x54, 0x66, 0x76, 0x9d, 0xee, 0x17, 0xd2,
            0xd2, 0x43, 0xec, 0x74, 0x12, 0xc2, 0xd7, 0x9b, 0xb6, 0xca, 0x2a, 0x8b, 0x72, 0xc9,
            0x92, 0xcd, 0x79, 0xd3, 0x5d, 0xdc, 0x77, 0xfd, 0xce, 0x56, 0x0a, 0xc8, 0xd1, 0xa4,
            0x5c, 0xab, 0xdb, 0x5a, 0xe3, 0xb4, 0x5e, 0xeb, 0xb4, 0xfd, 0xe2, 0x86, 0x69, 0x9a,
            0x49, 0x54, 0xd6, 0xf5, 0xa1, 0x66, 0xa5, 0xab, 0x89, 0x83, 0x71, 0xb0, 0xed, 0x00,
            0x85, 0xd0, 0x30, 0x43, 0x91, 0x49, 0xdf, 0x73, 0x0b, 0x47, 0xf3, 0xc3, 0x64, 0x5f,
            0x3b, 0xc1, 0xd4, 0x72, 0xb5, 0x06, 0x56, 0x2a, 0x22, 0x39, 0x85, 0x20, 0x8b, 0x22,
            0x49, 0x14, 0x84, 0x42, 0xd3, 0x0d, 0xa0, 0xa2, 0x9a, 0xb9, 0x73, 0xc1, 0x6d, 0x0c,
            0x06, 0x89, 0xe0, 0x95, 0x9c, 0xc2, 0x62, 0x38, 0xa8, 0xa6, 0x04, 0x2d, 0xb7, 0x95,
            0x35, 0x20, 0x8a, 0x41, 0x4e, 0x0c, 0x47, 0x06, 0x34, 0x26, 0x86, 0x50, 0x5b, 0x79,
            0x86, 0x7a, 0xa3, 0x79, 0xd6, 0x3a, 0xbf, 0xb8, 0xbc, 0xba, 0x86, 0x6e, 0xaf, 0x7f,
            0x77, 0xff, 0xf0, 0x18, 0x3c, 0x3d, 0xbf, 0x0c, 0x86, 0xaf, 0xa3, 0xb7, 0xf7, 0x8f,
            0xf1, 0x64, 0x3a, 0x9b, 0x2f, 0x96, 0x2b, 0x20, 0x21, 0x65, 0x18, 0xad, 0x63, 0xfe,
            0xb9, 0x11, 0x52, 0xe9, 0xe4, 0xcb, 0xa4, 0x36, 0xcb, 0x8b, 0x6d, 0xb9, 0x3b, 0xf9,
            0xc7, 0xbc, 0xf7, 0xfb, 0xb1, 0xf7, 0x37, 0x86, 0x63, 0x4e, 0xc7, 0x9c, 0x0e, 0x98,
            0xd3, 0x37,
        ];
        let expected_xml = "<?xml version=\"1.0\"?><w:document><w:body><w:p><w:r><w:t>Hello Velum</w:t></w:r></w:p><w:p><w:r><w:t>Testing dynamic Huffman block encoding with realistic XML repetition and varied characters 0123456789 ABCDEFGHIJKLMNOPQRSTUVWXYZ abcdefghijklmnopqrstuvwxyz!</w:t></w:r></w:p></w:body></w:document>".repeat(3);
        assert_eq!(inflate_raw(&dynamic_bytes).unwrap(), expected_xml.as_bytes());
        assert!(inflate_raw_limit(&fixed_bytes, 10).is_err());
    }

    #[test]
    fn extracts_docx_and_xlsx_from_zip() {
        let dir = std::env::temp_dir().join(format!("velum_inflate_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let docx_xml = br#"<?xml version="1.0"?><w:document><w:body><w:p><w:r><w:t>Title &amp; Intro</w:t></w:r></w:p><w:p><w:r><w:t>Col1</w:t><w:tab/><w:t>Col2</w:t></w:r></w:p></w:body></w:document>"#;
        let docx_path = dir.join("sample.docx");
        std::fs::write(&docx_path, build_minimal_zip(&[("word/document.xml", 0, docx_xml)])).unwrap();
        let doc_txt = extract_docx_text(&docx_path, 500).unwrap();
        assert_eq!(doc_txt, "Title & Intro\nCol1\tCol2");

        let sst = br#"<sst><si><t>Name</t></si><si><t>Score</t></si><si><r><t>Alice</t></r><rPh><t>skip</t></rPh></si></sst>"#;
        let sheet = br#"<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="C1" t="s"><v>1</v></c></row><row r="2"><c r="A2" t="s"><v>2</v></c><c r="B2"><v>42</v></c><c r="C2" t="inlineStr"><is><t>OK</t></is></c></row></sheetData></worksheet>"#;
        let xlsx_path = dir.join("sample.xlsx");
        std::fs::write(
            &xlsx_path,
            build_minimal_zip(&[
                ("xl/sharedStrings.xml", 0, sst),
                ("xl/worksheets/sheet1.xml", 0, sheet),
            ]),
        )
        .unwrap();
        let xl_txt = extract_xlsx_text(&xlsx_path, 50).unwrap();
        assert_eq!(xl_txt, "Name\t\tScore\nAlice\t42\tOK");

        let fixed_bytes: [u8; 49] = [
            0xf3, 0x48, 0xcd, 0xc9, 0xc9, 0x57, 0x08, 0x4b, 0xcd, 0x29, 0xcd, 0x55, 0x54, 0xf0,
            0xc0, 0xc9, 0x71, 0x49, 0x4d, 0xcb, 0x49, 0x2c, 0x49, 0x55, 0x28, 0x49, 0x2d, 0x2e,
            0x51, 0x28, 0x4b, 0x4d, 0x2e, 0xc9, 0x2f, 0x52, 0x30, 0x34, 0x32, 0x36, 0x31, 0x35,
            0x33, 0xb7, 0xb0, 0x34, 0xd0, 0x03, 0x00,
        ];
        let def_zip = dir.join("deflated.zip");
        std::fs::write(&def_zip, build_minimal_zip(&[("Note.txt", 8, &fixed_bytes)])).unwrap();
        let got = read_zip_entry_bytes(&def_zip, "note.txt", 1024).unwrap();
        assert_eq!(
            got,
            b"Hello Velum! Hello Velum! Hello Velum! Deflate test vector 1234567890."
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
