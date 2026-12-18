//! Ubisoft Connect's encrypted files (`*.vdat`, since version 175): its
//! library cache (`configurations.vdat`, `ownership/<account>.vdat`) and its
//! account (`user.vdat`).
//!
//! A `.vdat` file is a protobuf envelope around AES-256-GCM ciphertext (no
//! associated data):
//!
//! ```text
//! 1: envelope
//!    1: header
//!       1: 1
//!       2: key  {1: 1, 2: key id (32 hex digits), 3: nonce (12 bytes), 4: tag (16 bytes)}
//!       3: ""
//!    2: ciphertext
//! ```
//!
//! The 32-byte key is in `store/<key id>.bin` of the client's local folder,
//! sealed by `CryptProtectData` for the Windows user. On Windows that is
//! DPAPI's; in a Wine prefix it is Wine's (`dlls/crypt32/protectdata.c`),
//! whose 3DES key comes from the Windows user's name, a constant of Wine's
//! and the blob's salt, so it is read here without Wine.

use std::path::{Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};
use des::cipher::generic_array::GenericArray;
use des::cipher::{BlockDecrypt, KeyInit};
use des::TdesEde3;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use ring::digest::{Context as Digest, SHA1_FOR_LEGACY_USE_ONLY};

use crate::pbuf::{Fields, Value};
use crate::winpath::join_ci;
use crate::Place;

/// The extension of the encrypted files.
pub(crate) const EXTENSION: &str = "vdat";
/// The envelope's version and its cipher's number (AES-256-GCM).
const VERSION: u64 = 1;
const AES_256_GCM_NUMBER: u64 = 1;
const KEY_ID_LEN: usize = 32;
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;
const AES_KEY_LEN: usize = 32;
/// The Windows user of every Proton prefix.
const PROTON_USER: &str = "steamuser";

/// Whether `path` is a `.vdat` file (by its name).
pub(crate) fn is_encrypted(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION))
}

/// How the client's keys are unsealed in a [`Place`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Unsealer {
    /// Wine's `CryptProtectData`, by the Windows user names it may have used (`GetUserNameA`, without the NUL).
    Wine(Vec<Vec<u8>>),
    /// This PC's DPAPI, for the current user.
    Native,
}

impl Unsealer {
    pub(crate) fn of(place: &Place) -> Self {
        match place.prefix() {
            Some(prefix) => {
                let folders = crate::user_dirs(prefix);
                let names = folders.iter().filter_map(|dir| dir.file_name()).map(|n| n.to_string_lossy().into_owned());
                Unsealer::Wine(wine_user_names(names))
            }
            None => Unsealer::Native,
        }
    }

    fn unseal(&self, blob: &[u8]) -> Result<Vec<u8>> {
        match self {
            Unsealer::Wine(users) => wine_unprotect(blob, users),
            Unsealer::Native => heronite_platform::secret::unprotect_foreign(blob).context("Windows could not unseal it"),
        }
    }
}

/// The names `GetUserNameA` may give in a prefix whose users' folders are `folders`
/// (Wine's folder is the user's name): as UTF-8 and, when it fits, as Latin-1
/// (an ANSI code page), then Proton's.
fn wine_user_names(folders: impl IntoIterator<Item = String>) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = Vec::new();
    let mut add = |name: Vec<u8>| {
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    };
    for folder in folders.into_iter().chain([PROTON_USER.to_string()]) {
        add(folder.as_bytes().to_vec());
        if !folder.is_ascii() {
            if let Some(latin1) = folder.chars().map(|c| u8::try_from(u32::from(c)).ok()).collect::<Option<Vec<u8>>>() {
                add(latin1);
            }
        }
    }
    out
}

/// The plaintext of the `.vdat` file at `path`, whose key is in `<local>/store`
/// of the first of `locals` (the client's folders) that has it.
pub(crate) fn read(path: &Path, locals: &[PathBuf], unsealer: &Unsealer) -> Result<Vec<u8>> {
    let file = std::fs::read(path).with_context(|| format!("could not read {}", path.display()))?;
    let envelope = Envelope::parse(&file).with_context(|| format!("{} is not an encrypted file of Ubisoft Connect", path.display()))?;
    let key_rel = format!("store/{}.bin", envelope.key_id);
    let candidates: Vec<PathBuf> = locals.iter().map(|local| join_ci(local, &key_rel)).collect();
    let Some(key_path) = candidates.iter().find(|p| p.is_file()).or(candidates.first()) else { bail!("no folder to find its key in") };
    let sealed = std::fs::read(key_path).with_context(|| format!("its key {} could not be read", key_path.display()))?;
    let key = unsealer.unseal(&sealed).with_context(|| format!("its key {} could not be unsealed", key_path.display()))?;
    envelope.open(&key).with_context(|| format!("{} could not be decrypted", path.display()))
}

/// The parts of a `.vdat` file.
#[derive(Debug)]
struct Envelope<'a> {
    key_id: &'a str,
    nonce: &'a [u8],
    tag: &'a [u8],
    ciphertext: &'a [u8],
}

impl<'a> Envelope<'a> {
    fn parse(file: &'a [u8]) -> Result<Self> {
        let envelope = bytes_field(file, 1).context("no envelope")?;
        let header = bytes_field(envelope, 1).context("no header")?;
        let ciphertext = bytes_field(envelope, 2).context("no ciphertext")?;
        let key = bytes_field(header, 2).context("no key reference")?;
        let key_id = bytes_field(key, 2).context("no key id")?;
        let nonce = bytes_field(key, 3).context("no nonce")?;
        let tag = bytes_field(key, 4).context("no tag")?;
        ensure!(
            varint_field(header, 1) == Some(VERSION) && varint_field(key, 1) == Some(AES_256_GCM_NUMBER),
            "an envelope of another version or cipher"
        );
        let key_id = std::str::from_utf8(key_id).ok().filter(|id| id.len() == KEY_ID_LEN && id.bytes().all(|b| b.is_ascii_alphanumeric()));
        let Some(key_id) = key_id else { bail!("a key id that is no key id") };
        ensure!(nonce.len() == NONCE_LEN, "a nonce of {} bytes", nonce.len());
        ensure!(tag.len() == TAG_LEN, "a tag of {} bytes", tag.len());
        Ok(Self { key_id, nonce, tag, ciphertext })
    }

    fn open(&self, key: &[u8]) -> Result<Vec<u8>> {
        ensure!(key.len() == AES_KEY_LEN, "a key of {} bytes", key.len());
        let key = UnboundKey::new(&AES_256_GCM, key).map_err(|_| anyhow::anyhow!("an unusable key"))?;
        let nonce = Nonce::try_assume_unique_for_key(self.nonce).map_err(|_| anyhow::anyhow!("an unusable nonce"))?;
        let mut data = [self.ciphertext, self.tag].concat();
        let plain = LessSafeKey::new(key)
            .open_in_place(nonce, Aad::empty(), &mut data)
            .map_err(|_| anyhow::anyhow!("it failed authentication (another key, or a damaged file)"))?;
        Ok(plain.to_vec())
    }
}

/// The first field `number` of `message`, when it is bytes and the message reads to its end.
fn bytes_field(message: &[u8], number: u32) -> Option<&[u8]> {
    let mut fields = Fields::new(message);
    let found = fields.by_ref().find_map(|(n, v)| match (n, v) {
        (n, Value::Bytes(b)) if n == number => Some(b),
        _ => None,
    });
    // Read on: a cut message is no envelope.
    fields.by_ref().for_each(drop);
    found.filter(|_| !fields.is_malformed())
}

/// The first field `number` of `message`, when it is a number.
fn varint_field(message: &[u8], number: u32) -> Option<u64> {
    Fields::new(message).find_map(|(n, v)| match v {
        Value::Varint(x) if n == number => Some(x),
        _ => None,
    })
}

// Wine's `CryptProtectData` (dlls/crypt32/protectdata.c, with rsaenh's `CryptDeriveKey`).

/// `crypt32_protectdata_secret` without its NUL, which Wine leaves out of the hash.
const WINE_SECRET: &[u8] = b"I'm hunting wabbits";
/// `crypt_magic_str` with its NUL, in `info0` of every blob Wine writes.
const WINE_MAGIC: &[u8; 16] = b"Wine Crypt32 ok\0";
const CALG_3DES: u32 = 0x6603;
const CALG_SHA1: u32 = 0x8004;
/// 3DES's key length in bits: its effective length (Wine's) or what it is stored in.
const TDES_BITS: [u32; 2] = [168, 192];
const TDES_BLOCK: usize = 8;

/// What Wine's `CryptProtectData` sealed without entropy for one of `users`.
fn wine_unprotect(blob: &[u8], users: &[Vec<u8>]) -> Result<Vec<u8>> {
    let blob = WineBlob::parse(blob)?;
    users
        .iter()
        .find_map(|user| blob.open(user))
        .ok_or_else(|| anyhow::anyhow!("it was sealed for none of the prefix's Windows users ({})", names(users)))
}

fn names(users: &[Vec<u8>]) -> String {
    users.iter().map(|u| String::from_utf8_lossy(u)).collect::<Vec<_>>().join(", ")
}

/// The parts of a blob Wine's `CryptProtectData` wrote (its `unserialize`).
#[derive(Debug)]
struct WineBlob<'a> {
    salt: &'a [u8],
    cipher: &'a [u8],
    fingerprint: &'a [u8],
}

impl<'a> WineBlob<'a> {
    fn parse(blob: &'a [u8]) -> Result<Self> {
        let mut r = Reader(blob);
        let count0 = r.dword()?;
        let info0 = r.take(16)?;
        let count1 = r.dword()?;
        r.take(16)?;
        let null0 = r.dword()?;
        r.sized()?; // The description, as UTF-16.
        let cipher_alg = r.dword()?;
        let cipher_bits = r.dword()?;
        r.sized()?; // `data0`, Wine's magic again.
        let null1 = r.dword()?;
        let hash_alg = r.dword()?;
        r.dword()?; // The hash's length in bits.
        let salt = r.sized()?;
        let cipher = r.sized()?;
        let fingerprint = r.sized()?;
        // Wine's `valid_protect_data`; what follows the blob may be padding.
        ensure!(count0 == 1 && count1 == 1 && null0 == 0 && null1 == 0 && info0 == WINE_MAGIC, "not a blob of Wine's CryptProtectData");
        ensure!(
            cipher_alg == CALG_3DES && TDES_BITS.contains(&cipher_bits) && hash_alg == CALG_SHA1,
            "a blob of Wine's with another cipher or hash"
        );
        ensure!(!cipher.is_empty() && cipher.len() % TDES_BLOCK == 0, "a ciphertext of {} bytes", cipher.len());
        Ok(Self { salt, cipher, fingerprint })
    }

    /// The plaintext, when `user` sealed it: its padding and SHA-1 fingerprint check.
    fn open(&self, user: &[u8]) -> Option<Vec<u8>> {
        let cipher = TdesEde3::new_from_slice(&wine_key(user, self.salt)).ok()?;
        let mut data = self.cipher.to_vec();
        let mut chain = [0u8; TDES_BLOCK];
        for block in data.as_chunks_mut::<TDES_BLOCK>().0 {
            let next = *block;
            cipher.decrypt_block(GenericArray::from_mut_slice(block));
            block.iter_mut().zip(chain).for_each(|(b, c)| *b ^= c);
            chain = next;
        }
        let pad = usize::from(*data.last()?);
        let body = data.len().checked_sub(pad).filter(|_| (1..=TDES_BLOCK).contains(&pad))?;
        if !data[body..].iter().all(|&b| usize::from(b) == pad) {
            return None;
        }
        data.truncate(body);
        (sha1(&[&data]) == self.fingerprint).then_some(data)
    }
}

/// The 3DES key Wine derives: SHA-1 of the user's name with its NUL, Wine's
/// secret and the salt, stretched to 24 bytes as `CryptDeriveKey` does
/// (SHA-1 of the hash XOR 0x36 and of it XOR 0x5C, each padded to 64 bytes).
fn wine_key(user: &[u8], salt: &[u8]) -> [u8; 24] {
    let base = sha1(&[user, &[0], WINE_SECRET, salt]);
    let pad = |with: u8| {
        let mut block = [with; 64];
        block.iter_mut().zip(&base).for_each(|(b, h)| *b ^= h);
        block
    };
    let mut key = [0u8; 24];
    key[..20].copy_from_slice(&sha1(&[&pad(0x36)]));
    key[20..].copy_from_slice(&sha1(&[&pad(0x5C)])[..4]);
    key
}

fn sha1(parts: &[&[u8]]) -> Vec<u8> {
    let mut digest = Digest::new(&SHA1_FOR_LEGACY_USE_ONLY);
    parts.iter().for_each(|p| digest.update(p));
    digest.finish().as_ref().to_vec()
}

/// Little-endian `DWORD`s and length-prefixed parts, in order.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        ensure!(len <= self.0.len(), "a cut blob");
        let (head, tail) = self.0.split_at(len);
        self.0 = tail;
        Ok(head)
    }

    fn dword(&mut self) -> Result<u32> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn sized(&mut self) -> Result<&'a [u8]> {
        let len = usize::try_from(self.dword()?)?;
        self.take(len)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::pbuf::tests::Writer;
    use des::cipher::BlockEncrypt;
    use ring::aead::NONCE_LEN as RING_NONCE_LEN;
    use std::path::PathBuf;

    pub const KEY_ID: &str = "0123456789abcdef0123456789abcdef";
    pub const KEY: [u8; 32] = {
        let mut k = [0u8; 32];
        let mut i = 0;
        while i < 32 {
            k[i] = (i as u8).wrapping_mul(7).wrapping_add(3);
            i += 1;
        }
        k
    };

    /// Wine's `CryptProtectData` of `plain` for `user`, laid out as its `serialize`.
    pub fn wine_protect(plain: &[u8], user: &str, salt: &[u8]) -> Vec<u8> {
        let cipher = TdesEde3::new_from_slice(&wine_key(user.as_bytes(), salt)).unwrap();
        let pad = TDES_BLOCK - plain.len() % TDES_BLOCK;
        let mut data = plain.to_vec();
        data.extend(std::iter::repeat_n(pad as u8, pad));
        let mut chain = [0u8; TDES_BLOCK];
        for block in data.as_chunks_mut::<TDES_BLOCK>().0 {
            block.iter_mut().zip(chain).for_each(|(b, c)| *b ^= c);
            cipher.encrypt_block(GenericArray::from_mut_slice(block));
            chain = *block;
        }
        let dword = |out: &mut Vec<u8>, n: u32| out.extend_from_slice(&n.to_le_bytes());
        let sized = |out: &mut Vec<u8>, b: &[u8]| {
            out.extend_from_slice(&(b.len() as u32).to_le_bytes());
            out.extend_from_slice(b);
        };
        let mut out = Vec::new();
        dword(&mut out, 1);
        out.extend_from_slice(WINE_MAGIC);
        dword(&mut out, 1);
        out.extend_from_slice(WINE_MAGIC);
        dword(&mut out, 0);
        sized(&mut out, &[0, 0]);
        dword(&mut out, CALG_3DES);
        dword(&mut out, 168);
        sized(&mut out, WINE_MAGIC);
        dword(&mut out, 0);
        dword(&mut out, CALG_SHA1);
        dword(&mut out, 160);
        sized(&mut out, salt);
        sized(&mut out, &data);
        sized(&mut out, &sha1(&[plain]));
        out
    }

    /// A `.vdat` file of `plain` under `key`.
    pub fn seal(plain: &[u8], key_id: &str, key: &[u8; 32], nonce: [u8; 12]) -> Vec<u8> {
        let sealing = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).unwrap());
        let mut ct = plain.to_vec();
        let tag = sealing.seal_in_place_separate_tag(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut ct).unwrap();
        let key_ref = Writer::default().num(1, 1).text(2, key_id).bytes(3, &nonce).bytes(4, tag.as_ref()).0;
        let header = Writer::default().num(1, 1).bytes(2, &key_ref).text(3, "").0;
        let envelope = Writer::default().bytes(1, &header).bytes(2, &ct).0;
        Writer::default().bytes(1, &envelope).0
    }

    /// The client's local folder in a Proton prefix, with its key sealed for `user`.
    pub fn prefix_with_key(user: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join(format!("drive_c/users/{user}/AppData/Local/Ubisoft Game Launcher"));
        std::fs::create_dir_all(local.join("store")).unwrap();
        std::fs::write(local.join(format!("store/{KEY_ID}.bin")), wine_protect(&KEY, user, &[0x5A; 16])).unwrap();
        (dir, local)
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    // Written from protectdata.c and rsaenh.c with Node's OpenSSL, apart from this code:
    // `KEY` sealed for `steamuser` with the salt a0..af, and a `.vdat` of `KAT_PLAIN` under it.
    const KAT_BLOB: &str = "0100000057696e652043727970743332206f6b000100000057696e652043727970743332206f6b000000000002000000000003660000a80000001000000057696e652043727970743332206f6b000000000004800000a000000010000000a0a1a2a3a4a5a6a7a8a9aaabacadaeaf28000000879c5f823ad4fd0b3f7dfb3fb0aeba8d7f112e87f7bd557f11a88b367febd2e0bb7cd5008f5ed9f81400000064b5168088b6692cfd749ab0b699a8b5b225189b";
    const KAT_VDAT: &str = "0a680a4a080112440801122030313233343536373839616263646566303132333435363738396162636465661a0c101112131415161718191a1b22105abb15630cd7cd79bf0a220352f04fcf1a00121ad6e1a1bf14e13186f3c44f286753a02d7f95e92d6056347c65b4";
    const KAT_PLAIN: &[u8] = b"heronite vdat known answer";

    #[test]
    fn reads_what_an_independent_wine_and_vdat_writer_wrote() {
        let salt: Vec<u8> = (0xA0..=0xAF).collect();
        assert_eq!(wine_protect(&KEY, "steamuser", &salt), hex(KAT_BLOB), "the same layout as Wine's");
        let key = wine_unprotect(&hex(KAT_BLOB), &[b"steamuser".to_vec()]).unwrap();
        assert_eq!(key, KEY);
        let nonce: [u8; RING_NONCE_LEN] = std::array::from_fn(|i| 0x10 + i as u8);
        assert_eq!(seal(KAT_PLAIN, KEY_ID, &KEY, nonce), hex(KAT_VDAT));
        let vdat = hex(KAT_VDAT);
        assert_eq!(Envelope::parse(&vdat).unwrap().open(&key).unwrap(), KAT_PLAIN);
    }

    #[test]
    fn wine_unprotect_round_trips_for_its_user_only() {
        for plain in [&b""[..], b"x", b"exactly8", &KEY] {
            let blob = wine_protect(plain, "rafa", &[7; 16]);
            assert_eq!(wine_unprotect(&blob, &[b"steamuser".to_vec(), b"rafa".to_vec()]).unwrap(), plain);
            let err = wine_unprotect(&blob, &[b"steamuser".to_vec()]).unwrap_err();
            assert!(err.to_string().contains("none of the prefix's Windows users (steamuser)"), "{err}");
        }
    }

    #[test]
    fn wine_unprotect_refuses_what_wine_did_not_write() {
        let blob = wine_protect(&KEY, "steamuser", &[1; 16]);
        let users = [b"steamuser".to_vec()];
        let mut other = blob.clone();
        other[4] = b'X'; // Not Wine's magic: Windows' DPAPI, or another program's.
        assert!(wine_unprotect(&other, &users).unwrap_err().to_string().contains("not a blob of Wine's"));
        for len in [0, 3, 20, blob.len() - 1] {
            assert!(wine_unprotect(&blob[..len], &users).is_err(), "cut at {len}");
        }
        let mut flipped = blob.clone();
        let at = blob.len() - 30; // In the ciphertext.
        flipped[at] ^= 1;
        assert!(wine_unprotect(&flipped, &users).is_err());
        let mut padded = blob.clone();
        padded.extend([0; 32]); // Some programs pad it; Wine allows that.
        assert_eq!(wine_unprotect(&padded, &users).unwrap(), KEY);
    }

    #[test]
    fn user_names_from_the_prefix_then_protons() {
        let names = wine_user_names(["rafa".to_string(), "José".to_string(), "steamuser".to_string()]);
        let expected: Vec<Vec<u8>> = vec![b"rafa".to_vec(), "José".as_bytes().to_vec(), b"Jos\xe9".to_vec(), b"steamuser".to_vec()];
        assert_eq!(names, expected);
        assert_eq!(wine_user_names([]), [b"steamuser".to_vec()]);
    }

    #[test]
    fn reads_a_vdat_with_the_key_of_a_wine_user_that_is_not_steamuser() {
        let (dir, local) = prefix_with_key("rafa");
        let file = local.join("user.vdat");
        std::fs::write(&file, seal(b"account", KEY_ID, &KEY, [3; 12])).unwrap();
        let unsealer = Unsealer::of(&Place::Prefix(dir.path().to_path_buf()));
        assert_eq!(unsealer, Unsealer::Wine(vec![b"rafa".to_vec(), b"steamuser".to_vec()]));
        assert_eq!(read(&file, std::slice::from_ref(&local), &unsealer).unwrap(), b"account");
        // The key's folder in another case.
        std::fs::rename(local.join("store"), local.join("Store")).unwrap();
        assert_eq!(read(&file, std::slice::from_ref(&local), &unsealer).unwrap(), b"account");
    }

    #[test]
    fn says_why_a_vdat_cannot_be_read() {
        let (dir, local) = prefix_with_key("steamuser");
        let unsealer = Unsealer::of(&Place::Prefix(dir.path().to_path_buf()));
        let file = local.join("cache/configuration/configurations.vdat");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let error = |bytes: &[u8]| {
            std::fs::write(&file, bytes).unwrap();
            format!("{:#}", read(&file, std::slice::from_ref(&local), &unsealer).unwrap_err())
        };

        let good = seal(b"records", KEY_ID, &KEY, [9; 12]);
        assert!(error(&good[..good.len() - 5]).contains("is not an encrypted file"));
        assert!(error(b"plain protobuf? no").contains("is not an encrypted file"));
        assert!(error(&seal(b"records", "../../../../etc/passwd", &KEY, [9; 12])).contains("a key id that is no key id"));
        let wrong_key = [0xEE; 32];
        assert!(error(&seal(b"records", KEY_ID, &wrong_key, [9; 12])).contains("failed authentication"));
        let mut bad_tag = good.clone();
        let tag_at = good.windows(12).position(|w| w == [9; 12]).unwrap() + 12 + 2;
        bad_tag[tag_at] ^= 1;
        assert!(error(&bad_tag).contains("failed authentication"));
        assert!(error(&seal(b"records", "ffffffffffffffffffffffffffffffff", &KEY, [9; 12])).contains("its key"));

        std::fs::write(&file, &good).unwrap();
        assert_eq!(read(&file, std::slice::from_ref(&local), &unsealer).unwrap(), b"records");
        std::fs::remove_file(local.join(format!("store/{KEY_ID}.bin"))).unwrap();
        assert!(format!("{:#}", read(&file, std::slice::from_ref(&local), &unsealer).unwrap_err()).contains("could not be read"));
        assert!(read(&local.join("missing.vdat"), std::slice::from_ref(&local), &unsealer).is_err());
    }

    #[test]
    fn refuses_an_envelope_of_another_version_or_cipher() {
        let good = seal(b"x", KEY_ID, &KEY, [1; 12]);
        assert!(Envelope::parse(&good).is_ok());
        // `08 01` is the version (the header's first field), then the cipher (the key's first).
        for nth in [0, 1] {
            let mut other = good.clone();
            let at = other.windows(2).enumerate().filter(|(_, w)| *w == [0x08, 0x01]).nth(nth).unwrap().0;
            other[at + 1] = 2;
            assert!(Envelope::parse(&other).unwrap_err().to_string().contains("another version or cipher"));
        }
    }

    #[test]
    fn names_of_the_encrypted_files() {
        assert!(is_encrypted(Path::new("o/1234.VDAT")));
        assert!(!is_encrypted(Path::new("o/1234")));
    }
}
