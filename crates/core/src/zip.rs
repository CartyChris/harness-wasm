//! A minimal ZIP writer (entries stored, not compressed) so the workspace can
//! be taken off the phone in one tap without a compression library.

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for b in data {
        crc ^= u32::from(*b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

/// Jan 1 1980 00:00, the earliest time the format has: the same files always
/// give the same archive.
const DOS_DATE: u16 = 0x21;

pub fn store<'a>(files: impl IntoIterator<Item = (&'a str, &'a [u8])>) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut dir: Vec<u8> = Vec::new();
    let mut count = 0u16;
    let u16s = |v: &mut Vec<u8>, xs: &[u16]| xs.iter().for_each(|x| v.extend(x.to_le_bytes()));
    let u32s = |v: &mut Vec<u8>, xs: &[u32]| xs.iter().for_each(|x| v.extend(x.to_le_bytes()));
    for (name, body) in files {
        let at = out.len() as u32;
        let (crc, size) = (crc32(body), body.len() as u32);
        // Shared tail of both headers. Flag 0x800: names are UTF-8.
        let mut common = Vec::new();
        u16s(&mut common, &[20, 0x800, 0, 0, DOS_DATE]);
        u32s(&mut common, &[crc, size, size]);
        u16s(&mut common, &[name.len() as u16, 0]);
        u32s(&mut out, &[0x0403_4b50]);
        out.extend(&common);
        out.extend(name.as_bytes());
        out.extend(body);
        u32s(&mut dir, &[0x0201_4b50]);
        u16s(&mut dir, &[20]);
        dir.extend(&common);
        u16s(&mut dir, &[0, 0, 0]);
        u32s(&mut dir, &[0, at]);
        dir.extend(name.as_bytes());
        count += 1;
    }
    let (at, size) = (out.len() as u32, dir.len() as u32);
    out.extend(dir);
    u32s(&mut out, &[0x0605_4b50]);
    u16s(&mut out, &[0, 0, count, count]);
    u32s(&mut out, &[size, at]);
    u16s(&mut out, &[0]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_checksum_and_layout() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        let z = store([("a/b.txt", b"hello".as_slice()), ("c.txt", b"".as_slice())]);
        assert_eq!(&z[..4], b"PK\x03\x04");
        assert_eq!(&z[z.len() - 22..z.len() - 18], b"PK\x05\x06");
        assert_eq!(u16::from_le_bytes([z[z.len() - 12], z[z.len() - 11]]), 2);
        // The directory offset points at the first central header.
        let at = u32::from_le_bytes(z[z.len() - 6..z.len() - 2].try_into().unwrap()) as usize;
        assert_eq!(&z[at..at + 4], b"PK\x01\x02");
        if let Ok(dir) = std::env::var("HARNESS_ZIP_OUT") {
            std::fs::write(dir, &z).unwrap();
        }
    }
}
