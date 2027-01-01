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

#[derive(Clone, Debug, Default)]
pub struct MultiHashDigest {
    pub crc32: String,
    pub md5: String,
    pub sha1: String,
    pub sha256: String,
    pub sha512: String,
}

const CRC32_TABLE: [u32; 256] = {
    let mut t = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut c = i as u32;
        let mut j = 0;
        while j < 8 {
            if (c & 1) != 0 {
                c = 0xEDB8_8320 ^ (c >> 1);
            } else {
                c >>= 1;
            }
            j += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
};

const MD5_K: [u32; 64] = [
    0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
    0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
    0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
    0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
    0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
    0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
    0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
    0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
];

const MD5_S: [u32; 64] = [
    7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9,
    14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15,
    21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
];

const K512: [u64; 80] = [
    0x428a2f98d728ae22, 0x7137449123ef65cd, 0xb5c0fbcfec4d3b2f, 0xe9b5dba58189dbbc,
    0x3956c25bf348b538, 0x59f111f1b605d019, 0x923f82a4af194f9b, 0xab1c5ed5da6d8118,
    0xd807aa98a3030242, 0x12835b0145706fbe, 0x243185be4ee4b28c, 0x550c7dc3d5ffb4e2,
    0x72be5d74f27b896f, 0x80deb1fe3b1696b1, 0x9bdc06a725c71235, 0xc19bf174cf692694,
    0xe49b69c19ef14ad2, 0xefbe4786384f25e3, 0x0fc19dc68b8cd5b5, 0x240ca1cc77ac9c65,
    0x2de92c6f592b0275, 0x4a7484aa6ea6e483, 0x5cb0a9dcbd41fbd4, 0x76f988da831153b5,
    0x983e5152ee66dfab, 0xa831c66d2db43210, 0xb00327c898fb213f, 0xbf597fc7beef0ee4,
    0xc6e00bf33da88fc2, 0xd5a79147930aa725, 0x06ca6351e003826f, 0x142929670a0e6e70,
    0x27b70a8546d22ffc, 0x2e1b21385c26c926, 0x4d2c6dfc5ac42aed, 0x53380d139d95b3df,
    0x650a73548baf63de, 0x766a0abb3c77b2a8, 0x81c2c92e47edaee6, 0x92722c851482353b,
    0xa2bfe8a14cf10364, 0xa81a664bbc423001, 0xc24b8b70d0f89791, 0xc76c51a30654be30,
    0xd192e819d6ef5218, 0xd69906245565a910, 0xf40e35855771202a, 0x106aa07032bbd1b8,
    0x19a4c116b8d2d0c8, 0x1e376c085141ab53, 0x2748774cdf8eeb99, 0x34b0bcb5e19b48a8,
    0x391c0cb3c5c95a63, 0x4ed8aa4ae3418acb, 0x5b9cca4f7763e373, 0x682e6ff3d6b2b8a3,
    0x748f82ee5defb2fc, 0x78a5636f43172f60, 0x84c87814a1f0ab72, 0x8cc702081a6439ec,
    0x90befffa23631e28, 0xa4506cebde82bde9, 0xbef9a3f7b2c67915, 0xc67178f2e372532b,
    0xca273eceea26619c, 0xd186b8c721c0c207, 0xeada7dd6cde0eb1e, 0xf57d4f7fee6ed178,
    0x06f067aa72176fba, 0x0a637dc5a2c898a6, 0x113f9804bef90dae, 0x1b710b35131c471b,
    0x28db77f523047d84, 0x32caab7b40c72493, 0x3c9ebe0a15c9bebc, 0x431d67c49c100d4c,
    0x4cc5d4becb3e42b6, 0x597f299cfc657e2a, 0x5fcb6fab3ad6faec, 0x6c44198c4a475817,
];

#[inline]
fn compress_md5(state: &mut [u32; 4], chunk: &[u8]) {
    let mut m = [0u32; 16];
    for i in 0..16 {
        m[i] = u32::from_le_bytes([
            chunk[i * 4],
            chunk[i * 4 + 1],
            chunk[i * 4 + 2],
            chunk[i * 4 + 3],
        ]);
    }
    let [mut a, mut b, mut c, mut d] = *state;
    for i in 0..64 {
        let (f, g) = match i {
            0..=15 => ((b & c) | ((!b) & d), i),
            16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
            32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
            _ => (c ^ (b | (!d)), (7 * i) % 16),
        };
        let tmp = d;
        d = c;
        c = b;
        b = b.wrapping_add(
            a.wrapping_add(f)
                .wrapping_add(MD5_K[i])
                .wrapping_add(m[g])
                .rotate_left(MD5_S[i]),
        );
        a = tmp;
    }
    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
}

#[inline]
fn compress_sha1(state: &mut [u32; 5], chunk: &[u8]) {
    let mut w = [0u32; 80];
    for i in 0..16 {
        w[i] = u32::from_be_bytes([
            chunk[i * 4],
            chunk[i * 4 + 1],
            chunk[i * 4 + 2],
            chunk[i * 4 + 3],
        ]);
    }
    for i in 16..80 {
        w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
    }
    let [mut a, mut b, mut c, mut d, mut e] = *state;
    for i in 0..80 {
        let (f, k) = match i {
            0..=19 => ((b & c) | ((!b) & d), 0x5a82_7999u32),
            20..=39 => (b ^ c ^ d, 0x6ed9_eba1u32),
            40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1b_bcdcu32),
            _ => (b ^ c ^ d, 0xca62_c1d6u32),
        };
        let temp = a
            .rotate_left(5)
            .wrapping_add(f)
            .wrapping_add(e)
            .wrapping_add(k)
            .wrapping_add(w[i]);
        e = d;
        d = c;
        c = b.rotate_left(30);
        b = a;
        a = temp;
    }
    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
}

#[inline]
fn compress_sha512(state: &mut [u64; 8], chunk: &[u8]) {
    let mut w = [0u64; 80];
    for i in 0..16 {
        let o = i * 8;
        w[i] = u64::from_be_bytes([
            chunk[o],
            chunk[o + 1],
            chunk[o + 2],
            chunk[o + 3],
            chunk[o + 4],
            chunk[o + 5],
            chunk[o + 6],
            chunk[o + 7],
        ]);
    }
    for i in 16..80 {
        let s0 = w[i - 15].rotate_right(1) ^ w[i - 15].rotate_right(8) ^ (w[i - 15] >> 7);
        let s1 = w[i - 2].rotate_right(19) ^ w[i - 2].rotate_right(61) ^ (w[i - 2] >> 6);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for i in 0..80 {
        let s1 = e.rotate_right(14) ^ e.rotate_right(18) ^ e.rotate_right(41);
        let ch = (e & f) ^ ((!e) & g);
        let temp1 = h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(K512[i])
            .wrapping_add(w[i]);
        let s0 = a.rotate_right(28) ^ a.rotate_right(34) ^ a.rotate_right(39);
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

pub fn compute_multi_hash(path: &Path) -> Result<MultiHashDigest, String> {
    use std::fmt::Write as _;

    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let mut crc = 0xFFFF_FFFFu32;
    let mut md5_state: [u32; 4] = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    let mut sha1_state: [u32; 5] = [
        0x6745_2301,
        0xefcd_ab89,
        0x98ba_dcfe,
        0x1032_5476,
        0xc3d2_e1f0,
    ];
    let mut sha256_state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut sha512_state: [u64; 8] = [
        0x6a09e667f3bcc908,
        0xbb67ae8584caa73b,
        0x3c6ef372fe94f82b,
        0xa54ff53a5f1d36f1,
        0x510e527fade682d1,
        0x9b05688c2b3e6c1f,
        0x1f83d9abfb41bd6b,
        0x5be0cd19137e2179,
    ];

    let mut buf = vec![0u8; 256 * 1024];
    let mut block64 = [0u8; 64];
    let mut len64 = 0usize;
    let mut block128 = [0u8; 128];
    let mut len128 = 0usize;
    let mut total_bytes = 0u128;

    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        total_bytes += n as u128;

        for &b in &buf[..n] {
            crc = CRC32_TABLE[((crc ^ (b as u32)) & 0xFF) as usize] ^ (crc >> 8);
        }

        let mut idx = 0usize;
        if len64 > 0 {
            let take = (64 - len64).min(n);
            block64[len64..len64 + take].copy_from_slice(&buf[..take]);
            len64 += take;
            idx += take;
            if len64 == 64 {
                compress_md5(&mut md5_state, &block64);
                compress_sha1(&mut sha1_state, &block64);
                compress(&mut sha256_state, &block64);
                len64 = 0;
            }
        }
        while idx + 64 <= n {
            let chunk = &buf[idx..idx + 64];
            compress_md5(&mut md5_state, chunk);
            compress_sha1(&mut sha1_state, chunk);
            compress(&mut sha256_state, chunk);
            idx += 64;
        }
        if idx < n {
            let rem = n - idx;
            block64[..rem].copy_from_slice(&buf[idx..n]);
            len64 = rem;
        }

        let mut idx128 = 0usize;
        if len128 > 0 {
            let take = (128 - len128).min(n);
            block128[len128..len128 + take].copy_from_slice(&buf[..take]);
            len128 += take;
            idx128 += take;
            if len128 == 128 {
                compress_sha512(&mut sha512_state, &block128);
                len128 = 0;
            }
        }
        while idx128 + 128 <= n {
            compress_sha512(&mut sha512_state, &buf[idx128..idx128 + 128]);
            idx128 += 128;
        }
        if idx128 < n {
            let rem = n - idx128;
            block128[..rem].copy_from_slice(&buf[idx128..n]);
            len128 = rem;
        }
    }

    let total_bits_64 = (total_bytes as u64).wrapping_mul(8);
    let mut md5_block = block64;
    let mut md5_len = len64;
    md5_block[md5_len] = 0x80;
    md5_len += 1;
    if md5_len > 56 {
        md5_block[md5_len..64].fill(0);
        compress_md5(&mut md5_state, &md5_block);
        md5_len = 0;
    }
    md5_block[md5_len..56].fill(0);
    md5_block[56..64].copy_from_slice(&total_bits_64.to_le_bytes());
    compress_md5(&mut md5_state, &md5_block);

    block64[len64] = 0x80;
    len64 += 1;
    if len64 > 56 {
        block64[len64..64].fill(0);
        compress_sha1(&mut sha1_state, &block64);
        compress(&mut sha256_state, &block64);
        len64 = 0;
    }
    block64[len64..56].fill(0);
    block64[56..64].copy_from_slice(&total_bits_64.to_be_bytes());
    compress_sha1(&mut sha1_state, &block64);
    compress(&mut sha256_state, &block64);

    let total_bits_128 = total_bytes.wrapping_mul(8);
    block128[len128] = 0x80;
    len128 += 1;
    if len128 > 112 {
        block128[len128..128].fill(0);
        compress_sha512(&mut sha512_state, &block128);
        len128 = 0;
    }
    block128[len128..112].fill(0);
    block128[112..128].copy_from_slice(&total_bits_128.to_be_bytes());
    compress_sha512(&mut sha512_state, &block128);

    let crc32 = format!("{:08x}", !crc);

    let mut md5 = String::with_capacity(32);
    for w in md5_state {
        for b in w.to_le_bytes() {
            let _ = write!(&mut md5, "{b:02x}");
        }
    }

    let mut sha1 = String::with_capacity(40);
    for w in sha1_state {
        let _ = write!(&mut sha1, "{w:08x}");
    }

    let mut sha256 = String::with_capacity(64);
    for w in sha256_state {
        let _ = write!(&mut sha256, "{w:08x}");
    }

    let mut sha512 = String::with_capacity(128);
    for w in sha512_state {
        let _ = write!(&mut sha512, "{w:016x}");
    }

    Ok(MultiHashDigest {
        crc32,
        md5,
        sha1,
        sha256,
        sha512,
    })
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
    fn multi_hash_matches_known_vectors() {
        let dir = std::env::temp_dir().join(format!("velum_multihash_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let empty_p = dir.join("empty.bin");
        std::fs::write(&empty_p, b"").unwrap();
        let empty = compute_multi_hash(&empty_p).unwrap();
        assert_eq!(empty.crc32, "00000000");
        assert_eq!(empty.md5, "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(empty.sha1, "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(
            empty.sha256,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            empty.sha512,
            "cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e"
        );

        let abc_p = dir.join("abc.bin");
        std::fs::write(&abc_p, b"abc").unwrap();
        let abc = compute_multi_hash(&abc_p).unwrap();
        assert_eq!(abc.crc32, "352441c2");
        assert_eq!(abc.md5, "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(abc.sha1, "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            abc.sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            abc.sha512,
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );

        let long_p = dir.join("long.bin");
        let long_msg = b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu";
        std::fs::write(&long_p, long_msg).unwrap();
        let long_d = compute_multi_hash(&long_p).unwrap();
        assert_eq!(long_d.sha256, sha256_file(&long_p).unwrap());
        assert_eq!(
            long_d.sha512,
            "8e959b75dae313da8cf4f72814fc143f8f7779c6eb9f7fa17299aeadb6889018501d289e4900f7e4331b99dec4b5433ac7d329eeb6dd26545e96e55b874be909"
        );

        let _ = std::fs::remove_dir_all(&dir);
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
