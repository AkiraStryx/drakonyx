//! The files that extensions come in: whether the maker and the store really signed one, and unpacking it.
//! Nothing in such a file is trusted: its names, sizes and lengths may all be made up to do harm.

use crate::extensions::Store;
use ring::{digest::{digest, SHA256}, signature::*};
use std::{collections::HashSet, fs, io::Write, path::Path};

const MAX_HEADER: usize = 1 << 20;
const MAX_FILES: usize = 20_000;
/// Of one file, and of all together, once unpacked.
const MAX_FILE: u64 = 200 << 20;
const MAX_ALL: u64 = 800 << 20;

const DAMAGED: &str = "The extension's file is damaged, so it was not added.";
const UNSIGNED: &str = "The extension isn't signed properly, so it was not added.";
const UNSAFE: &str = "The extension holds files that could do harm, so it was not added.";
const TOO_BIG: &str = "The extension is too big.";
const DISK: &str = "The extension could not be saved. Check that there is enough space on the disk.";

/// The SHA-256 of the key that Google signs everything in its store with, from crx_verifier.cc of Chromium.
const GOOGLE: [u8; 32] = [
    0x61, 0xf7, 0xf2, 0xa6, 0xbf, 0xcf, 0x74, 0xcd, 0x0b, 0xc1, 0xfe, 0x24, 0x97, 0xcc, 0x9b, 0x04,
    0x25, 0x4c, 0x65, 0x8f, 0x79, 0xf2, 0x14, 0x53, 0x92, 0x86, 0x7e, 0xa8, 0x36, 0x63, 0x67, 0xcf,
];

/// A file whose signatures are all good.
#[derive(Debug)]
pub struct Package<'a> {
    pub id: String,
    /// The maker's public key, which the id is made from.
    pub key: Vec<u8>,
    pub zip: &'a [u8],
}

/// The letters a to p stand for the first half of the key's hash.
fn id_of(hash: &[u8]) -> String {
    hash.iter().take(16).flat_map(|b| [b >> 4, b & 15]).map(|n| (b'a' + n) as char).collect()
}

fn sha(data: &[u8]) -> [u8; 32] {
    digest(&SHA256, data).as_ref().try_into().unwrap()
}

/// Checks the signatures. Files of Chrome's store need Google's besides the maker's. Opera's store only has files of the
/// old kind (version 2), which its maker alone signs, with SHA-1: that keeps updates to the same maker, while what the
/// store itself vouches for is only known from the connection to it. No other store may send that kind.
pub fn open(data: &[u8], store: Store) -> Result<Package<'_>, String> {
    open_with(data, store, &GOOGLE)
}

fn open_with<'a>(data: &'a [u8], store: Store, google: &[u8; 32]) -> Result<Package<'a>, String> {
    let rest = data.strip_prefix(b"Cr24").ok_or(DAMAGED)?;
    let (version, rest) = u32_at(rest).ok_or(DAMAGED)?;
    match (version, store) {
        (3, _) => version_3(rest, store, google),
        (2, Store::Opera) => version_2(rest),
        (2, _) => Err(UNSIGNED.into()),
        _ => Err(DAMAGED.into()),
    }
}

fn version_2(rest: &[u8]) -> Result<Package<'_>, String> {
    let (key_size, rest) = u32_at(rest).ok_or(DAMAGED)?;
    let (signature_size, rest) = u32_at(rest).ok_or(DAMAGED)?;
    if key_size > MAX_HEADER || signature_size > MAX_HEADER {
        return Err(DAMAGED.into());
    }
    let (key, rest) = rest.split_at_checked(key_size).ok_or(DAMAGED)?;
    let (signature, zip) = rest.split_at_checked(signature_size).ok_or(DAMAGED)?;
    let bare = bare_key(key, RSA).ok_or(UNSIGNED)?;
    UnparsedPublicKey::new(&RSA_PKCS1_1024_8192_SHA1_FOR_LEGACY_USE_ONLY, bare).verify(zip, signature).map_err(|_| UNSIGNED)?;
    Ok(Package { id: id_of(&sha(key)), key: key.into(), zip })
}

fn version_3<'a>(rest: &'a [u8], store: Store, google: &[u8; 32]) -> Result<Package<'a>, String> {
    let (size, rest) = u32_at(rest).ok_or(DAMAGED)?;
    if size > MAX_HEADER {
        return Err(DAMAGED.into());
    }
    let (header, zip) = rest.split_at_checked(size).ok_or(DAMAGED)?;
    let header = fields(header).ok_or(DAMAGED)?;
    let signed = only(&header, 10_000).ok_or(DAMAGED)?;
    let id = fields(signed).and_then(|f| only(&f, 1).filter(|id| id.len() == 16)).ok_or(DAMAGED)?;
    let message = [b"CRX3 SignedData\0", &(signed.len() as u32).to_le_bytes()[..], signed, zip].concat();
    let (mut maker, mut by_google) = (None, false);
    // 2: signed with RSA, 3: with an elliptic curve. Each one has to be good, as in Chromium. There are three usually.
    let proofs: Vec<_> = header.iter().filter(|(n, _)| matches!(n, 2 | 3)).collect();
    if proofs.len() > 16 {
        return Err(DAMAGED.into());
    }
    for (n, proof) in proofs {
        let proof = fields(proof).ok_or(DAMAGED)?;
        let (key, signature) = only(&proof, 1).zip(only(&proof, 2)).ok_or(DAMAGED)?;
        let (kind, how): (_, &dyn VerificationAlgorithm) =
            if *n == 2 { (RSA, &RSA_PKCS1_1024_8192_SHA256_FOR_LEGACY_USE_ONLY) } else { (P256, &ECDSA_P256_SHA256_ASN1) };
        let bare = bare_key(key, kind).ok_or(UNSIGNED)?;
        UnparsedPublicKey::new(how, bare).verify(&message, signature).map_err(|_| UNSIGNED)?;
        let hash = sha(key);
        by_google |= hash == *google;
        if hash[..16] == *id {
            maker = Some(key);
        }
    }
    let key = maker.ok_or(UNSIGNED)?.to_vec();
    if store == Store::Chrome && !by_google {
        return Err(UNSIGNED.into());
    }
    Ok(Package { id: id_of(id), key, zip })
}

fn u32_at(data: &[u8]) -> Option<(usize, &[u8])> {
    let (n, rest) = data.split_first_chunk()?;
    Some((u32::from_le_bytes(*n) as usize, rest))
}

/// The fields of a protobuf message that hold bytes, with their numbers.
fn fields(mut data: &[u8]) -> Option<Vec<(u64, &[u8])>> {
    fn number(data: &mut &[u8]) -> Option<u64> {
        let mut n = 0;
        for shift in (0..64).step_by(7) {
            let (b, rest) = data.split_first()?;
            *data = rest;
            n |= u64::from(b & 127) << shift;
            if b & 128 == 0 {
                return Some(n);
            }
        }
        None
    }
    let mut found = vec![];
    while !data.is_empty() {
        let tag = number(&mut data)?;
        let size = match tag & 7 {
            0 => { number(&mut data)?; continue }
            1 => 8,
            2 => usize::try_from(number(&mut data)?).ok()?,
            5 => 4,
            _ => return None,
        };
        let (value, rest) = data.split_at_checked(size)?;
        data = rest;
        if tag & 7 == 2 {
            found.push((tag >> 3, value));
        }
    }
    Some(found)
}

/// The one field with this number. None if there are more, as readers may disagree on which one counts.
fn only<'a>(fields: &[(u64, &'a [u8])], number: u64) -> Option<&'a [u8]> {
    let mut all = fields.iter().filter(|(n, _)| *n == number);
    all.next().filter(|_| all.next().is_none()).map(|(_, v)| *v)
}

/// How a key says what kind it is, in DER.
const RSA: &[u8] = b"\x30\x0d\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x01\x01\x05\x00";
const P256: &[u8] = b"\x30\x13\x06\x07\x2a\x86\x48\xce\x3d\x02\x01\x06\x08\x2a\x86\x48\xce\x3d\x03\x01\x07";

/// Takes the key itself out of a SubjectPublicKeyInfo, as `ring` wants it.
fn bare_key<'a>(info: &'a [u8], kind: &[u8]) -> Option<&'a [u8]> {
    /// What is in the element, if it is of this type and nothing follows.
    fn inside(data: &[u8], tag: u8) -> Option<&[u8]> {
        let (size, rest) = match *data.strip_prefix(&[tag])? {
            [n @ 0..=127, ref rest @ ..] => (n as usize, rest),
            [0x81, n, ref rest @ ..] => (n as usize, rest),
            [0x82, a, b, ref rest @ ..] => (usize::from(a) << 8 | usize::from(b), rest),
            _ => return None,
        };
        (rest.len() == size).then_some(rest)
    }
    inside(inside(info, 0x30)?.strip_prefix(kind)?, 3)?.strip_prefix(&[0])
}

struct Entry<'a> {
    name: &'a str,
    packed: &'a [u8],
    size: usize,
    deflated: bool,
    sum: u32,
}

/// Unpacks into `to`, which must be empty, all but "_metadata": those are the store's lists of hashes and what the engine
/// makes of rules for blocking, which it has to make itself. Leaves half of it there if something is wrong.
pub fn unpack(zip: &[u8], to: &Path) -> Result<(), String> {
    for e in entries(zip)? {
        if e.name.split('/').next().is_some_and(|f| f.eq_ignore_ascii_case("_metadata")) {
            continue;
        }
        let path = to.join(e.name);
        if e.name.ends_with('/') {
            fs::create_dir_all(path).map_err(|_| DISK)?;
            continue;
        }
        let data = if e.deflated {
            miniz_oxide::inflate::decompress_to_vec_with_limit(e.packed, e.size).map_err(|_| DAMAGED)?
        } else {
            e.packed.into()
        };
        if data.len() != e.size || crc(&data) != e.sum {
            return Err(DAMAGED.into());
        }
        fs::create_dir_all(path.parent().ok_or(UNSAFE)?).map_err(|_| DISK)?;
        // Never over another file, even if Windows takes two names for the same that `entries` doesn't.
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(path)
            .map_err(|e| if e.kind() == std::io::ErrorKind::AlreadyExists { UNSAFE } else { DISK })?;
        file.write_all(&data).map_err(|_| DISK)?;
    }
    Ok(())
}

/// Reads the list at the end of the archive. Every file is checked before the first is written.
fn entries(zip: &[u8]) -> Result<Vec<Entry<'_>>, String> {
    let u16_at = |at: usize| Some(u16::from_le_bytes(zip.get(at..at.checked_add(2)?)?.try_into().ok()?) as usize);
    let u32_at = |at: usize| Some(u32::from_le_bytes(zip.get(at..at.checked_add(4)?)?.try_into().ok()?) as usize);
    // Its comment may be up to 64 KB, and has to end where the file does.
    let end = (zip.len().saturating_sub(22 + 0xffff)..=zip.len().checked_sub(22).ok_or(DAMAGED)?).rev()
        .find(|at| zip[*at..].starts_with(b"PK\x05\x06") && u16_at(at + 20) == Some(zip.len() - at - 22)).ok_or(DAMAGED)?;
    let list = || Some((u16_at(end + 10)?, u32_at(end + 12)?, u32_at(end + 16)?));
    let (count, size, mut at) = list().ok_or(DAMAGED)?;
    if u32_at(end + 4) != Some(0) || u16_at(end + 8) != Some(count) || at.checked_add(size) != Some(end) {
        return Err(DAMAGED.into());
    }
    if count > MAX_FILES {
        return Err(TOO_BIG.into());
    }
    let (mut all, mut names, mut total) = (vec![], HashSet::new(), 0);
    for _ in 0..count {
        let read = || {
            let is_file = zip.get(at..)?.starts_with(b"PK\x01\x02");
            let (made_by, flags, method, sum) = (u16_at(at + 4)?, u16_at(at + 8)?, u16_at(at + 10)?, u32_at(at + 16)?);
            let (packed, size, name) = (u32_at(at + 20)?, u32_at(at + 24)?, u16_at(at + 28)?);
            let next = at + 46 + name + u16_at(at + 30)? + u16_at(at + 32)?;
            let (attributes, start) = (u32_at(at + 38)?, u32_at(at + 42)?);
            let name = zip.get(at + 46..at + 46 + name)?;
            // The same is said again in front of the file itself. Sizes may be missing there.
            let same = zip.get(start..)?.starts_with(b"PK\x03\x04") && u16_at(start + 8)? == method && zip.get(start + 30..start + 30 + u16_at(start + 26)?)? == name;
            let data = start + 30 + name.len() + u16_at(start + 28)?;
            let data = zip.get(data..data.checked_add(packed)?).filter(|_| data + packed <= end)?;
            // Not encrypted.
            let known = is_file && same && next <= end && flags & 0x2041 == 0 && (method == 8 || method == 0 && packed == size);
            // Links and devices of Unix. 0 is a system that doesn't say.
            let plain = made_by >> 8 != 3 || matches!(attributes >> 28, 0 | 4 | 8);
            known.then_some((Entry { name: std::str::from_utf8(name).ok()?, packed: data, size, deflated: method == 8, sum: sum as u32 }, plain, next))
        };
        let (entry, plain, next) = read().ok_or(DAMAGED)?;
        at = next;
        total += entry.size as u64;
        if entry.size as u64 > MAX_FILE || total > MAX_ALL {
            return Err(TOO_BIG.into());
        }
        let folder = entry.name.strip_suffix('/');
        if !plain || !is_safe(folder.unwrap_or(entry.name)) || crate::webext::is_reserved(folder.unwrap_or(entry.name)) || folder.is_some() && entry.size > 0 || !names.insert(folder.unwrap_or(entry.name).to_lowercase()) {
            return Err(UNSAFE.into());
        }
        all.push(entry);
    }
    if at != end {
        return Err(DAMAGED.into());
    }
    Ok(all)
}

/// Whether Windows takes the name for a file below the folder, called just like that.
pub fn is_safe(name: &str) -> bool {
    let part = |p: &str| {
        let stem = p.split('.').next().unwrap_or(p).trim_end().to_uppercase();
        let numbered = stem.strip_prefix("COM").or(stem.strip_prefix("LPT")).is_some_and(|n| n.chars().count() == 1 && n.chars().all(|c| c.is_ascii_digit() || "¹²³".contains(c)));
        !p.is_empty() && p.len() <= 200 && !p.ends_with(['.', ' ']) && !p.contains(|c: char| c.is_control() || "<>:\"|?*\\".contains(c))
            && !numbered && !["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "CLOCK$"].contains(&stem.as_str())
    };
    name.len() <= 400 && name.split('/').all(part)
}

/// The checksum in zip files.
fn crc(data: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let (mut table, mut i) = ([0; 256], 0);
        while i < 256 {
            let (mut c, mut bit) = (i as u32, 0);
            while bit < 8 {
                c = if c & 1 == 1 { 0xedb8_8320 ^ c >> 1 } else { c >> 1 };
                bit += 1;
            }
            table[i] = c;
            i += 1;
        }
        table
    };
    !data.iter().fold(!0, |c, b| TABLE[((c ^ u32::from(*b)) & 255) as usize] ^ c >> 8)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use base64::{prelude::BASE64_STANDARD, Engine};
    use ring::rand::SystemRandom;

    /// A file for a made-up archive: name, content, and what `spoil` changes.
    pub struct File<'a> { pub name: &'a str, pub data: &'a [u8], pub system: u8, pub mode: u32, pub packed: bool, pub size: Option<u32>, pub flags: u16 }
    pub fn file<'a>(name: &'a str, data: &'a [u8]) -> File<'a> {
        File { name, data, system: 3, mode: 0o100644, packed: true, size: None, flags: 0x800 }
    }

    pub fn zip(files: &[File]) -> Vec<u8> {
        let (mut out, mut list) = (vec![], vec![]);
        for f in files {
            let start = out.len() as u32;
            let packed = if f.packed { miniz_oxide::deflate::compress_to_vec(f.data, 6) } else { f.data.to_vec() };
            let mut same = vec![20, 0];
            same.extend(f.flags.to_le_bytes());
            same.extend([if f.packed { 8 } else { 0 }, 0, 0, 0, 0, 0]);
            for n in [crc(f.data), packed.len() as u32, f.size.unwrap_or(f.data.len() as u32)] {
                same.extend(n.to_le_bytes());
            }
            same.extend((f.name.len() as u16).to_le_bytes());
            same.extend([0, 0]);
            out.extend(b"PK\x03\x04");
            out.extend(&same);
            out.extend(f.name.bytes());
            out.extend(packed);
            list.extend(b"PK\x01\x02");
            list.extend([20, f.system]);
            list.extend(&same);
            list.extend([0; 6]);
            list.extend((f.mode << 16).to_le_bytes());
            list.extend(start.to_le_bytes());
            list.extend(f.name.bytes());
        }
        let (start, count) = (out.len() as u32, (files.len() as u16).to_le_bytes());
        out.extend(&list);
        out.extend(b"PK\x05\x06\0\0\0\0");
        out.extend([count, count].concat());
        out.extend((list.len() as u32).to_le_bytes());
        out.extend(start.to_le_bytes());
        out.extend([0, 0]);
        out
    }

    pub struct Signer(EcdsaKeyPair);
    impl Signer {
        pub fn new() -> Self {
            let rng = SystemRandom::new();
            let key = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
            Self(EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, key.as_ref(), &rng).unwrap())
        }
        pub fn key(&self) -> Vec<u8> {
            [&[0x30, 0x59][..], P256, &[3, 0x42, 0], self.0.public_key().as_ref()].concat()
        }
        pub fn id(&self) -> String {
            id_of(&sha(&self.key()))
        }
    }

    fn field(number: u64, data: &[u8]) -> Vec<u8> {
        let (mut out, mut n) = (vec![], number << 3 | 2);
        for part in [None, Some(data.len() as u64)] {
            n = part.unwrap_or(n);
            while n > 127 {
                out.push(n as u8 | 128);
                n >>= 7;
            }
            out.push(n as u8);
        }
        out.extend(data);
        out
    }

    /// The id is that of the first signer.
    pub fn crx(signers: &[&Signer], zip: &[u8]) -> Vec<u8> {
        crx_with(&sha(&signers[0].key())[..16], signers, zip, &[])
    }

    fn crx_with(id: &[u8], signers: &[&Signer], zip: &[u8], more: &[u8]) -> Vec<u8> {
        let signed = field(1, id);
        let message = [b"CRX3 SignedData\0", &(signed.len() as u32).to_le_bytes()[..], &signed, zip].concat();
        let mut header = more.to_vec();
        for s in signers {
            let signature = s.0.sign(&SystemRandom::new(), &message).unwrap();
            header.extend(field(3, &[field(1, &s.key()), field(2, signature.as_ref())].concat()));
        }
        header.extend(field(10_000, &signed));
        [b"Cr24\x03\0\0\0", &(header.len() as u32).to_le_bytes()[..], &header, zip].concat()
    }

    #[test]
    fn the_right_signatures_are_needed() {
        let (maker, google, other) = (Signer::new(), Signer::new(), Signer::new());
        let hash = sha(&google.key());
        let archive = zip(&[file("manifest.json", b"{}")]);
        let good = crx(&[&maker, &google], &archive);
        let p = open_with(&good, Store::Chrome, &hash).unwrap();
        assert_eq!((p.id, p.key, p.zip), (maker.id(), maker.key(), &archive[..]));
        // Not Google's real key, not signed by Google at all, or signed by someone else.
        assert_eq!(open(&good, Store::Chrome).unwrap_err(), UNSIGNED);
        assert_eq!(open_with(&crx(&[&maker], &archive), Store::Chrome, &hash).unwrap_err(), UNSIGNED);
        assert_eq!(open_with(&crx(&[&maker, &other], &archive), Store::Chrome, &hash).unwrap_err(), UNSIGNED);
        assert!(open(&crx(&[&maker], &archive), Store::Opera).is_ok());
        // An id that belongs to none of the keys.
        assert_eq!(open_with(&crx_with(&[7; 16], &[&maker, &google], &archive, &[]), Store::Chrome, &hash).unwrap_err(), UNSIGNED);
        // Google's key, but with a signature of another: every single one has to be good.
        let forged = field(3, &[field(1, &google.key()), field(2, b"0")].concat());
        assert_eq!(open_with(&crx_with(&sha(&maker.key())[..16], &[&maker], &archive, &forged), Store::Chrome, &hash).unwrap_err(), UNSIGNED);
        // Two of what there may be one of.
        assert_eq!(open_with(&crx_with(&sha(&maker.key())[..16], &[&maker, &google], &archive, &field(10_000, b"")), Store::Chrome, &hash).unwrap_err(), DAMAGED);
        // Any byte that is changed or missing, all of it.
        for at in 0..good.len() {
            let mut bad = good.clone();
            bad[at] ^= 1;
            assert!(open_with(&bad, Store::Chrome, &hash).is_err(), "byte {at}");
            assert!(open_with(&good[..at], Store::Chrome, &hash).is_err(), "only {at}");
        }
        assert!(open_with(&[&good[..], b"x"].concat(), Store::Chrome, &hash).is_err());
        assert!(open(b"Cr24\x03\0\0\0\xff\xff\xff\xff", Store::Opera).is_err());
        assert!(open(b"Cr24\x02\0\0\0\xff\xff\xff\xff\xff\xff\xff\xff", Store::Opera).is_err());
    }

    /// Made with OpenSSL, as is `V3`: one key of RSA.
    const V2: &str = "Q3IyNAIAAAAmAQAAAAEAADCCASIwDQYJKoZIhvcNAQEBBQADggEPADCCAQoCggEBAOMx1VM2uscZ75i6rHEKIOxByQbLfQuKjjWJQAqkcRBG9U5urP4xZDp5krDO6uY07fKUgLlAx1waf6mw4kCisE8hJ/vXUsm1gON8eDJ/VAHlSddA3dNro/cizPDAumvtw+WcieA6d8jYY2rqXlpxCPvEF8oeOTReEUbzPfpIlKCNERhh/BLzRMj1+8BANm2Wp6t8cCoVee+Otu9RG0P67LFwnKN6w6pADB8wOkQf7ekUtixKuDLaBRro9Hw/j10VjyWkJEi16/+N9vlOA4sAZ+gHmZmQLloI9W3ZsoTBRkG37bTNmlTELFM73yFFNxhGd9ggnJhpdZhAUjSj6/xxr7UCAwEAATxch//2DA8NzyLm7Gthc5AvrVn3t/qlYeZGGxd48WxIj/D+4BNRbyfD0JiN2we2LxpqRu45EmCvGbLqlJwSXMsoGKApcCjgZ+/VL5Ym/z8ffy2HwyT99BYAsvtoDT1DrslUFvh1U7OeeCNogJ6nVkQVvTW42HAOdqV+BvdjnhXIYK67q0vjCLPrPsu9tU2ZDMUoBG3fS4WR9QZUim1RjCOO00IMC+n4i/HKAo81Hbe9I4KicjkfOJ99/B/074pBTz2MSFV+H4Gqtom/G38CKQCjYbBcdre4Dd5lo83e3FgRquUQGUo1tEWFzCFcDb/toV65ciQ9/sI1aGzKCQfo7O1QSwMEFAAAAAgAAAAhXOQdoj4qAAAALwAAAA0AAABtYW5pZmVzdC5qc29uq1bKTczLTEstLokvSy0qzszPU7Iy1lHKS8xNVbJSClHSUYILKxkq1QIAUEsBAhQAFAAAAAgAAAAhXOQdoj4qAAAALwAAAA0AAAAAAAAAAAAAAIABAAAAAG1hbmlmZXN0Lmpzb25QSwUGAAAAAAEAAQA7AAAAVQAAAAAA";
    const V3: &str = "Q3IyNAMAAABFAgAAEqwECqYCMIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA4zHVUza6xxnvmLqscQog7EHJBst9C4qONYlACqRxEEb1Tm6s/jFkOnmSsM7q5jTt8pSAuUDHXBp/qbDiQKKwTyEn+9dSybWA43x4Mn9UAeVJ10Dd02uj9yLM8MC6a+3D5ZyJ4Dp3yNhjaupeWnEI+8QXyh45NF4RRvM9+kiUoI0RGGH8EvNEyPX7wEA2bZanq3xwKhV5746271EbQ/rssXCco3rDqkAMHzA6RB/t6RS2LEq4MtoFGuj0fD+PXRWPJaQkSLXr/432+U4DiwBn6AeZmZAuWgj1bdmyhMFGQbfttM2aVMQsUzvfIUU3GEZ32CCcmGl1mEBSNKPr/HGvtQIDAQABEoACuShHKqkaJRkJ8NfVuRbNbihzGIdVczoW4sw4gXr21Wli08rdwJv4L5Y32jmYKvd390S+7ROeyN9TSjbEVZF0ya6k60N/YcSguUncZda5uhq+BKkQxBI5DYW1I4bcz8/HsNeG5r7w+JcomGWxR9tQbZ2X20XvQqh9sJQGaRQ8UsvL1LU95d1jrzTt4tVClF8NSdAoTgedMiqhFPyWCDFYj+pAIxOzVURg+Kj8ipLDIKqsZexLrQpBDpe/cTScJsU2NcwJ2LKn2lP7ILdMoKnGFypV4j8eQ78StTtUR4oO/1WVsceyPa4T66PXIDT0XGUPlAAJOfgm6CL41hulGU8jsoLxBBIKEEqkj/3fL7yCCXFghrpOMp5QSwMEFAAAAAgAAAAhXOQdoj4qAAAALwAAAA0AAABtYW5pZmVzdC5qc29uq1bKTczLTEstLokvSy0qzszPU7Iy1lHKS8xNVbJSClHSUYILKxkq1QIAUEsBAhQAFAAAAAgAAAAhXOQdoj4qAAAALwAAAA0AAAAAAAAAAAAAAIABAAAAAG1hbmlmZXN0Lmpzb25QSwUGAAAAAAEAAQA7AAAAVQAAAAAA";
    const ID: &str = "ekkeippnnpcplmicajhbgaiglkeodcjo";

    #[test]
    fn files_signed_with_rsa() {
        let (old, new) = (BASE64_STANDARD.decode(V2).unwrap(), BASE64_STANDARD.decode(V3).unwrap());
        for data in [&old, &new] {
            let p = open(data, Store::Opera).unwrap();
            assert_eq!(p.id, ID);
            assert_eq!(entries(p.zip).unwrap()[0].name, "manifest.json");
            // Never from Chrome's store.
            assert_eq!(open(data, Store::Chrome).unwrap_err(), UNSIGNED);
            for at in 0..data.len() {
                let mut bad = data.clone();
                bad[at] ^= 1;
                assert!(open(&bad, Store::Opera).is_err(), "byte {at}");
            }
        }
    }

    fn unpacked(name: &str, zip: &[u8]) -> (std::path::PathBuf, Result<(), String>) {
        let dir = std::env::temp_dir().join(format!("ember-crx-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let result = unpack(zip, &dir);
        (dir, result)
    }

    fn refused(name: &str, zip: &[u8]) -> String {
        let (dir, result) = unpacked(name, zip);
        fs::remove_dir_all(dir).unwrap();
        result.unwrap_err()
    }

    #[test]
    fn unpacks_what_is_fine() {
        let long = "x".repeat(100_000);
        let mut stored = file("a/b/plain.txt", b"plain");
        (stored.packed, stored.system) = (false, 0);
        let mut folder = file("empty/", b"");
        (folder.packed, folder.mode) = (false, 0o040755);
        let (dir, result) = unpacked("fine", &zip(&[file("manifest.json", b"{}"), stored, folder, file("nothing", b""), file("a/\u{e4}.js", long.as_bytes()), file("_metadata/x.json", b"{}"), file("_Metadata/y.json", b"{}")]));
        assert_eq!(result, Ok(()));
        assert_eq!(fs::read(dir.join("a/b/plain.txt")).unwrap(), b"plain");
        assert_eq!(fs::read(dir.join("a/\u{e4}.js")).unwrap(), long.as_bytes());
        assert_eq!(fs::read(dir.join("nothing")).unwrap(), b"");
        assert!(dir.join("empty").is_dir() && !dir.join("_metadata").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nothing_gets_out_of_the_folder() {
        for name in ["../x", "a/../../x", "a/..", ".", "./x", "/x", "//server/x", "a//x", "C:/x", "C:x", "c:", "x:stream", "a\\..\\x", "\\x", "\\\\?\\C:\\x", "NUL", "con.txt", "a/COM1",
            "lpt9.js", "com\u{b9}", "aux .txt", "x.", "x ", "a./x", "a\0b", "a\nb", "a?", "a*", "a|b", "<a", "", "/", "conin$"] {
            let (dir, result) = unpacked("out", &zip(&[file("ok", b"1"), file(name, b"2")]));
            assert_eq!(result.unwrap_err(), UNSAFE, "{name:?}");
            // Not even the good ones before it.
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
            fs::remove_dir_all(dir).unwrap();
        }
        for fine in ["COM10", "console.js", "nul_.js", "a..b", ".hidden", "com.js", "lpt"] {
            assert!(is_safe(fine), "{fine}");
        }
        for names in [["a", "a"], ["a", "A"], ["\u{e4}", "\u{c4}"], ["a", "a/"]] {
            assert_eq!(refused("twice", &zip(&names.map(|n| file(n, b"")))), UNSAFE, "{names:?}");
        }
        // A file where another needs a folder.
        refused("both", &zip(&[file("a", b"1"), file("a/b", b"2")]));
        for mode in [0o120777, 0o020666, 0o060666, 0o010666, 0o140666] {
            let mut link = file("link", b"C:/Windows");
            link.mode = mode;
            assert_eq!(refused("link", &zip(&[link])), UNSAFE);
        }
    }

    #[test]
    fn bombs_and_damage() {
        let zeros = vec![0; 1 << 20];
        let claims = |size| { let mut f = file("x", &zeros); f.size = Some(size); zip(&[f]) };
        // It says less or more than there is, or too much.
        for size in [0, 10, (1 << 20) - 1, (1 << 20) + 1] {
            assert_eq!(refused("bomb", &claims(size)), DAMAGED);
        }
        for size in [MAX_FILE as u32 + 1, u32::MAX] {
            assert_eq!(refused("bomb", &claims(size)), TOO_BIG);
        }
        let names: Vec<String> = (0..MAX_FILES + 1).map(|n| n.to_string()).collect();
        let many = |size, count: usize| zip(&names[..count].iter().map(|n| { let mut f = file(n, b""); f.size = size; f }).collect::<Vec<_>>());
        assert_eq!(entries(&many(Some(MAX_FILE as u32), 5)).err().unwrap(), TOO_BIG);
        assert_eq!(entries(&many(None, names.len())).err().unwrap(), TOO_BIG);
        assert_eq!(entries(&many(None, MAX_FILES)).unwrap().len(), MAX_FILES);
        let mut secret = file("x", b"1");
        secret.flags = 1;
        assert_eq!(refused("secret", &zip(&[secret])), DAMAGED);
        // Nothing here may make it panic.
        let good = zip(&[file("a/b", b"some text"), file("c", b"")]);
        for at in 0..good.len() {
            let _ = entries(&good[..at]).map(|_| panic!("only {at}"));
            for change in [1, 0x80, 0xff] {
                let mut bad = good.clone();
                bad[at] ^= change;
                let _ = entries(&bad);
            }
        }
        // The name in front of the file is another one.
        let mut two = good.clone();
        two[30] = b'z';
        assert_eq!(entries(&two).err().unwrap(), DAMAGED);
        assert_eq!(crc(b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn protobuf() {
        assert_eq!(fields(&[8, 5, 0x12, 2, 1, 2, 0x1d, 0, 0, 0, 0, 0x21, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap(), [(2, &[1, 2][..])]);
        for bad in [&[0x12, 3, 1][..], &[0x12], &[0x80], &[0xff; 11], &[0x13], &[0x12, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 1]] {
            assert!(fields(bad).is_none(), "{bad:?}");
        }
    }
}
