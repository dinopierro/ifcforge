// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Identifiers: the path of an IFCX node is a UUID. An IFC `GlobalId` is
//! the same 128 bits compressed into 22 characters, so an object keeps
//! its identity between IFC and IFCX (the buildingSMART examples do the
//! same). Nodes that have no `GlobalId` (bodies, styles, materials) get a
//! name-based UUID (version 5, RFC 9562), the same for the same name.

const GUID_CHARS: &[u8; 64] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz_$";

/// The 128 bits of a `GlobalId`, if it is one (22 characters of the IFC
/// base 64, the first one at most 3).
pub fn guid_value(g: &str) -> Option<u128> {
    let b = g.as_bytes();
    if b.len() != 22 {
        return None;
    }
    let mut v: u128 = 0;
    for (i, &c) in b.iter().enumerate() {
        let d = GUID_CHARS.iter().position(|&x| x == c)? as u128;
        if i == 0 && d > 3 {
            return None;
        }
        v = (v << 6) | d;
    }
    Some(v)
}

/// A 128-bit value as a `GlobalId`.
pub fn compress_guid(v: u128) -> String {
    let mut s = String::with_capacity(22);
    s.push(GUID_CHARS[(v >> 126) as usize] as char);
    for i in 0..21 {
        s.push(GUID_CHARS[((v >> (120 - 6 * i)) & 63) as usize] as char);
    }
    s
}

/// A 128-bit value as a UUID string (`8-4-4-4-12`, lower case).
pub fn uuid_text(v: u128) -> String {
    let h = format!("{v:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

/// The 128 bits of a UUID string (with or without hyphens, any case).
pub fn uuid_value(u: &str) -> Option<u128> {
    let hex: String = u.chars().filter(|c| *c != '-').collect();
    if hex.len() != 32 || u.len() > 36 {
        return None;
    }
    u128::from_str_radix(&hex, 16).ok()
}

/// The UUID of a `GlobalId`.
pub fn guid_to_uuid(g: &str) -> Option<String> {
    guid_value(g).map(uuid_text)
}

/// The `GlobalId` of a UUID.
pub fn uuid_to_guid(u: &str) -> Option<String> {
    uuid_value(u).map(compress_guid)
}

/// The namespace of the name-based UUIDs ifcforge makes (itself a version
/// 5 UUID of `ifcforge.ifcx` in the URL namespace of RFC 9562).
const NAMESPACE: u128 = 0x6ba7_b811_9dad_11d1_80b4_00c0_4fd4_30c8;

/// A name-based UUID (version 5): the same name gives the same UUID.
pub fn name_uuid(name: &str) -> String {
    let mut data = NAMESPACE.to_be_bytes().to_vec();
    data.extend_from_slice(b"ifcforge.ifcx:");
    data.extend_from_slice(name.as_bytes());
    let h = sha1(&data);
    let mut b = [0u8; 16];
    b.copy_from_slice(&h[..16]);
    b[6] = (b[6] & 0x0F) | 0x50;
    b[8] = (b[8] & 0x3F) | 0x80;
    uuid_text(u128::from_be_bytes(b))
}

/// SHA-1 (FIPS 180-4), for name-based UUIDs only.
pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let mut msg = data.to_vec();
    let bits = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bits.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let t = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, v) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_known_values() {
        let hex = |b: [u8; 20]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        assert_eq!(hex(sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(
            hex(sha1(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hex(sha1(&[b'a'; 1000])),
            "291e9a6c66994949b57ba5e650361e98fc36b1ba"
        );
    }

    #[test]
    fn global_ids_are_uuids() {
        // The project of the buildingSMART sample scene, as its IFC5
        // example writes it.
        assert_eq!(
            guid_to_uuid("2Ndyd$OSX7s9A04nc4lyye").unwrap(),
            "979fc9ff-61c8-47d8-9280-131984bfcf28"
        );
        assert_eq!(
            uuid_to_guid("979fc9ff-61c8-47d8-9280-131984bfcf28").unwrap(),
            "2Ndyd$OSX7s9A04nc4lyye"
        );
        assert_eq!(guid_to_uuid("not a guid"), None);
        assert_eq!(guid_to_uuid("ZZZZZZZZZZZZZZZZZZZZZZ"), None);
        let u = name_uuid("style:1,0,0,1");
        assert_eq!(u.len(), 36);
        assert_eq!(&u[14..15], "5");
        assert_eq!(u, name_uuid("style:1,0,0,1"));
        assert_ne!(u, name_uuid("style:0,1,0,1"));
    }
}
