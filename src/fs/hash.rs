use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let mut buf = vec![0u8; 256 * 1024];
    let mut block = [0u8; 64];
    let mut block_len = 0usize;
    let mut total_bits = 0u64;

    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total_bits = total_bits.wrapping_add((n as u64) * 8);
        let mut idx = 0;
        if block_len > 0 {
            let take = (64 - block_len).min(n);
            block[block_len..block_len + take].copy_from_slice(&buf[..take]);
            block_len += take;
            idx += take;
            if block_len == 64 {
                compress(&mut state, &block);
                block_len = 0;
            }
        }
        while idx + 64 <= n {
            compress(&mut state, &buf[idx..idx + 64]);
            idx += 64;
        }
        if idx < n {
            let rem = n - idx;
            block[..rem].copy_from_slice(&buf[idx..n]);
            block_len = rem;
        }
    }

    block[block_len] = 0x80;
    block_len += 1;
    if block_len > 56 {
        block[block_len..64].fill(0);
        compress(&mut state, &block);
        block_len = 0;
    }
    block[block_len..56].fill(0);
    block[56..64].copy_from_slice(&total_bits.to_be_bytes());
    compress(&mut state, &block);

    let mut hex = String::with_capacity(64);
    for w in state {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{w:08x}");
    }
    Ok(hex)
}

#[inline]
fn compress(state: &mut [u32; 8], chunk: &[u8]) {
    let mut w = [0u32; 64];
    for i in 0..16 {
        w[i] = u32::from_be_bytes([
            chunk[i * 4],
            chunk[i * 4 + 1],
            chunk[i * 4 + 2],
            chunk[i * 4 + 3],
        ]);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
    }

    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let temp1 = h.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let temp2 = s0.wrapping_add(maj);

        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(temp1);
        d = c;
        c = b;
        b = a;
        a = temp1.wrapping_add(temp2);
    }

    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
    state[5] = state[5].wrapping_add(f);
    state[6] = state[6].wrapping_add(g);
    state[7] = state[7].wrapping_add(h);
}

#[derive(Clone, Debug)]
pub struct ZipEntryInfo {
    pub name: String,
    pub uncomp_size: u64,
    pub is_dir: bool,
    pub modified_unix: u64,
}

fn dos_datetime_to_unix(dos_time: u16, dos_date: u16) -> u64 {
    if dos_date == 0 {
        return 0;
    }
    let sec = ((dos_time & 0x1f) * 2) as u64;
    let min = ((dos_time >> 5) & 0x3f) as u64;
    let hour = ((dos_time >> 11) & 0x1f) as u64;
    let day = (dos_date & 0x1f).max(1) as i64;
    let month = ((dos_date >> 5) & 0x0f).clamp(1, 12) as i64;
    let year = ((dos_date >> 9) & 0x7f) as i64 + 1980;
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    if days < 0 {
        return 0;
    }
    (days as u64) * 86400 + hour.min(23) * 3600 + min.min(59) * 60 + sec.min(59)
}

pub fn inspect_zip(path: &Path, limit: usize) -> Option<Vec<ZipEntryInfo>> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len < 22 || limit == 0 {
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
    let mut cd_size = u32::from_le_bytes([tail[eocd + 12], tail[eocd + 13], tail[eocd + 14], tail[eocd + 15]]) as u64;
    let mut cd_offset = u32::from_le_bytes([tail[eocd + 16], tail[eocd + 17], tail[eocd + 18], tail[eocd + 19]]) as u64;

    if eocd >= 20
        && (total_entries == 0xFFFF || cd_size == 0xFFFF_FFFF || cd_offset == 0xFFFF_FFFF)
        && tail[eocd - 20..eocd - 16] == [0x50, 0x4b, 0x06, 0x07]
    {
        let loc = eocd - 20;
        let zip64_eocd_off = u64::from_le_bytes([
            tail[loc + 8],
            tail[loc + 9],
            tail[loc + 10],
            tail[loc + 11],
            tail[loc + 12],
            tail[loc + 13],
            tail[loc + 14],
            tail[loc + 15],
        ]);
        if zip64_eocd_off.saturating_add(56) <= len {
            file.seek(SeekFrom::Start(zip64_eocd_off)).ok()?;
            let mut z64 = [0u8; 56];
            file.read_exact(&mut z64).ok()?;
            if z64[0..4] == [0x50, 0x4b, 0x06, 0x06] {
                total_entries = u64::from_le_bytes([
                    z64[32], z64[33], z64[34], z64[35], z64[36], z64[37], z64[38], z64[39],
                ]);
                cd_size = u64::from_le_bytes([
                    z64[40], z64[41], z64[42], z64[43], z64[44], z64[45], z64[46], z64[47],
                ]);
                cd_offset = u64::from_le_bytes([
                    z64[48], z64[49], z64[50], z64[51], z64[52], z64[53], z64[54], z64[55],
                ]);
            }
        }
    }

    if cd_offset.saturating_add(cd_size) > len {
        return None;
    }

    let cd_end = cd_offset + cd_size;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    reader.seek(SeekFrom::Start(cd_offset)).ok()?;
    let mut cur = cd_offset;
    let mut hdr = [0u8; 46];
    let mut var_buf = Vec::with_capacity(512);
    let max_entries = (total_entries as usize).min(limit);
    let mut entries = Vec::with_capacity(max_entries);

    while cur + 46 <= cd_end && entries.len() < limit {
        reader.read_exact(&mut hdr).ok()?;
        if hdr[0..4] != [0x50, 0x4b, 0x01, 0x02] {
            break;
        }
        let dos_time = u16::from_le_bytes([hdr[12], hdr[13]]);
        let dos_date = u16::from_le_bytes([hdr[14], hdr[15]]);
        let mut uncomp = u32::from_le_bytes([hdr[24], hdr[25], hdr[26], hdr[27]]) as u64;
        let name_len = u16::from_le_bytes([hdr[28], hdr[29]]) as usize;
        let extra_len = u16::from_le_bytes([hdr[30], hdr[31]]) as usize;
        let comment_len = u16::from_le_bytes([hdr[32], hdr[33]]) as usize;
        let next_pos = cur
            .saturating_add(46)
            .saturating_add(name_len as u64)
            .saturating_add(extra_len as u64)
            .saturating_add(comment_len as u64);
        if cur + 46 + name_len as u64 > cd_end || next_pos > cd_end {
            break;
        }

        let need = name_len + if uncomp == 0xFFFF_FFFF { extra_len } else { 0 };
        var_buf.resize(need, 0);
        if need > 0 {
            reader.read_exact(&mut var_buf).ok()?;
        }
        let tail_skip = (name_len + extra_len + comment_len).saturating_sub(need);
        if tail_skip > 0 {
            reader.seek(SeekFrom::Current(tail_skip as i64)).ok()?;
        }
        if uncomp == 0xFFFF_FFFF && extra_len >= 4 {
            let extra = &var_buf[name_len..name_len + extra_len];
            let mut ep = 0usize;
            while ep + 4 <= extra.len() {
                let tag = u16::from_le_bytes([extra[ep], extra[ep + 1]]);
                let sz = u16::from_le_bytes([extra[ep + 2], extra[ep + 3]]) as usize;
                ep += 4;
                if ep + sz > extra.len() {
                    break;
                }
                if tag == 0x0001 && sz >= 8 {
                    uncomp = u64::from_le_bytes([
                        extra[ep],
                        extra[ep + 1],
                        extra[ep + 2],
                        extra[ep + 3],
                        extra[ep + 4],
                        extra[ep + 5],
                        extra[ep + 6],
                        extra[ep + 7],
                    ]);
                    break;
                }
                ep += sz;
            }
        }
        let name = String::from_utf8_lossy(&var_buf[..name_len]).to_string();
        let is_dir = name.ends_with('/') || name.ends_with('\\');
        entries.push(ZipEntryInfo {
            name,
            uncomp_size: uncomp,
            is_dir,
            modified_unix: dos_datetime_to_unix(dos_time, dos_date),
        });
        cur = next_pos;
    }
    Some(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_known_digest() {
        let tmp = std::env::temp_dir().join("velum_sha256_test.bin");
        std::fs::write(&tmp, b"abc").unwrap();
        let digest = sha256_file(&tmp).unwrap();
        let _ = std::fs::remove_file(&tmp);
        assert_eq!(
            digest,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn inspect_zip_rejects_spoofed_eocd_comment() {
        let tmp = std::env::temp_dir().join("velum_spoof_zip_test.zip");
        let mut data = vec![0u8; 32];
        data[0..4].copy_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
        data[20..22].copy_from_slice(&0u16.to_le_bytes());
        std::fs::write(&tmp, &data).unwrap();
        let res = inspect_zip(&tmp, 10);
        let _ = std::fs::remove_file(&tmp);
        assert!(res.is_none());
    }

    #[test]
    fn inspect_zip_reads_zip64_entry() {
        let tmp = std::env::temp_dir().join("velum_zip64_test.zip");
        let name = b"giant.iso";
        let extra = {
            let mut e = vec![0u8; 12];
            e[0..2].copy_from_slice(&0x0001u16.to_le_bytes());
            e[2..4].copy_from_slice(&8u16.to_le_bytes());
            e[4..12].copy_from_slice(&(6_000_000_000u64).to_le_bytes());
            e
        };
        let mut cd = vec![0u8; 46 + name.len() + extra.len()];
        cd[0..4].copy_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
        cd[24..28].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        cd[28..30].copy_from_slice(&(name.len() as u16).to_le_bytes());
        cd[30..32].copy_from_slice(&(extra.len() as u16).to_le_bytes());
        cd[46..46 + name.len()].copy_from_slice(name);
        cd[46 + name.len()..].copy_from_slice(&extra);

        let mut z64_eocd = vec![0u8; 56];
        z64_eocd[0..4].copy_from_slice(&[0x50, 0x4b, 0x06, 0x06]);
        z64_eocd[32..40].copy_from_slice(&1u64.to_le_bytes());
        z64_eocd[40..48].copy_from_slice(&(cd.len() as u64).to_le_bytes());
        z64_eocd[48..56].copy_from_slice(&0u64.to_le_bytes());

        let mut z64_loc = vec![0u8; 20];
        z64_loc[0..4].copy_from_slice(&[0x50, 0x4b, 0x06, 0x07]);
        z64_loc[8..16].copy_from_slice(&(cd.len() as u64).to_le_bytes());

        let mut eocd = vec![0u8; 22];
        eocd[0..4].copy_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
        eocd[10..12].copy_from_slice(&0xFFFFu16.to_le_bytes());
        eocd[12..16].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        eocd[16..20].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());

        let mut buf = Vec::new();
        buf.extend_from_slice(&cd);
        buf.extend_from_slice(&z64_eocd);
        buf.extend_from_slice(&z64_loc);
        buf.extend_from_slice(&eocd);

        std::fs::write(&tmp, &buf).unwrap();
        let entries = inspect_zip(&tmp, 10).unwrap();
        let _ = std::fs::remove_file(&tmp);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "giant.iso");
        assert_eq!(entries[0].uncomp_size, 6_000_000_000);
    }
}
