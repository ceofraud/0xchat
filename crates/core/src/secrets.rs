//! Encryption for the secrets `config.json` keeps (NickServ passwords), so
//! the file itself never holds them in the clear — a config pasted into a
//! bug report, synced or backed up elsewhere doesn't give them away.
//!
//! ChaCha20-Poly1305 under a random 256-bit key kept in [`KEY_FILE`] next
//! to the config, owner-only. Anyone who can read both files can still
//! decrypt; the point is that the config alone is not enough.
//!
//! A sealed value reads `v1.<hex(nonce ‖ ciphertext ‖ tag)>`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305, NONCE_LEN};
use ring::rand::{SecureRandom, SystemRandom};

/// The key file's name, in the same directory as the file it protects.
pub const KEY_FILE: &str = "secret.key";

const PREFIX: &str = "v1.";
const KEY_LEN: usize = 32;
/// Binds a ciphertext to its purpose: a sealed value can't be passed off as
/// some other kind of secret a later version might seal with the same key.
const AAD: &[u8] = b"0xchat config secret v1";

/// Keys already read or created this run, by key-file path.
static KEYS: Mutex<Option<HashMap<PathBuf, [u8; KEY_LEN]>>> = Mutex::new(None);

/// Encrypt `plain` under the key in `dir`, creating the key on first use.
pub fn seal(dir: &Path, plain: &str) -> Result<String, String> {
    let key = key_in(dir, true)?;
    let mut nonce = [0u8; NONCE_LEN];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| "no system randomness available".to_string())?;
    let mut buf = plain.as_bytes().to_vec();
    aead_key(&key)
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(AAD),
            &mut buf,
        )
        .map_err(|_| "encryption failed".to_string())?;
    let mut out = String::with_capacity(PREFIX.len() + 2 * (NONCE_LEN + buf.len()));
    out.push_str(PREFIX);
    for b in nonce.iter().chain(&buf) {
        out.push_str(&format!("{b:02x}"));
    }
    Ok(out)
}

/// Decrypt a value [`seal`] produced with the key in `dir`.
pub fn open(dir: &Path, sealed: &str) -> Result<String, String> {
    let hex = sealed
        .strip_prefix(PREFIX)
        .ok_or_else(|| "not a sealed value".to_string())?;
    let bytes = from_hex(hex).ok_or_else(|| "not a sealed value".to_string())?;
    if bytes.len() < NONCE_LEN + CHACHA20_POLY1305.tag_len() {
        return Err("sealed value is truncated".into());
    }
    let key = key_in(dir, false)?;
    let (nonce, rest) = bytes.split_at(NONCE_LEN);
    let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| "bad nonce".to_string())?;
    let mut buf = rest.to_vec();
    let plain = aead_key(&key)
        .open_in_place(nonce, Aad::from(AAD), &mut buf)
        .map_err(|_| format!("it does not match the key in {KEY_FILE}"))?;
    String::from_utf8(plain.to_vec()).map_err(|_| "decrypted value is not text".to_string())
}

fn aead_key(key: &[u8; KEY_LEN]) -> LessSafeKey {
    LessSafeKey::new(UnboundKey::new(&CHACHA20_POLY1305, key).expect("a 32-byte key"))
}

/// The key in `dir`, read once per run. A missing key is created only when
/// `create` is set: opening with a fresh key could never succeed, and
/// would leave a key behind that no longer matches anything saved.
fn key_in(dir: &Path, create: bool) -> Result<[u8; KEY_LEN], String> {
    let path = dir.join(KEY_FILE);
    let mut keys = KEYS.lock().map_err(|_| "key cache poisoned".to_string())?;
    let keys = keys.get_or_insert_with(HashMap::new);
    // a key file deleted while running: sealing with the remembered key
    // would write values nothing can open next launch, so start a new
    // one (each save seals every secret afresh)
    if create && !path.exists() {
        keys.remove(&path);
    }
    if let Some(key) = keys.get(&path) {
        return Ok(*key);
    }
    let key = match std::fs::read_to_string(&path) {
        Ok(text) => {
            parse_key(&text).ok_or_else(|| format!("{} is not a valid key file", path.display()))?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && create => create_key(&path)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("{} is missing", path.display()))
        }
        Err(e) => return Err(format!("{} could not be read: {e}", path.display())),
    };
    keys.insert(path, key);
    Ok(key)
}

fn create_key(path: &Path) -> Result<[u8; KEY_LEN], String> {
    use std::io::Write;

    let mut key = [0u8; KEY_LEN];
    SystemRandom::new()
        .fill(&mut key)
        .map_err(|_| "no system randomness available".to_string())?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let text: String = key.iter().map(|b| format!("{b:02x}")).collect();
    match options.open(path) {
        Ok(mut file) => {
            file.write_all(text.as_bytes())
                .and_then(|()| file.sync_all())
                .map_err(|e| format!("{}: {e}", path.display()))?;
            Ok(key)
        }
        // another process got there first: use its key, not ours
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let text =
                std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
            parse_key(&text).ok_or_else(|| format!("{} is not a valid key file", path.display()))
        }
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn parse_key(text: &str) -> Option<[u8; KEY_LEN]> {
    from_hex(text.trim())?.try_into().ok()
}

fn from_hex(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "0xchat_secrets_{tag}_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_sealed_value_opens_to_the_original_and_hides_it() {
        let dir = scratch_dir("round_trip");
        let sealed = seal(&dir, "hunter2 ünïcode").unwrap();
        assert!(sealed.starts_with(PREFIX));
        assert!(!sealed.contains("hunter2"));
        assert_eq!(open(&dir, &sealed).unwrap(), "hunter2 ünïcode");
        // a fresh nonce each time
        assert_ne!(seal(&dir, "hunter2 ünïcode").unwrap(), sealed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn the_key_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch_dir("perm");
        seal(&dir, "x").unwrap();
        let mode = std::fs::metadata(dir.join(KEY_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_value_from_another_key_or_tampered_does_not_open() {
        let a = scratch_dir("key_a");
        let b = scratch_dir("key_b");
        let sealed = seal(&a, "secret").unwrap();
        seal(&b, "other").unwrap();
        assert!(open(&b, &sealed).is_err());
        let mut tampered = sealed.clone();
        let last = tampered.pop().unwrap();
        tampered.push(if last == '0' { '1' } else { '0' });
        assert!(open(&a, &tampered).is_err());
        assert!(open(&a, "plain text").is_err());
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn a_key_file_deleted_while_running_is_replaced_not_assumed() {
        let dir = scratch_dir("deleted");
        seal(&dir, "x").unwrap();
        std::fs::remove_file(dir.join(KEY_FILE)).unwrap();
        let sealed = seal(&dir, "after").unwrap();
        assert!(dir.join(KEY_FILE).exists());
        // what a fresh launch would do: read the key from disk
        KEYS.lock().unwrap().as_mut().unwrap().clear();
        assert_eq!(open(&dir, &sealed).unwrap(), "after");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn opening_without_a_key_does_not_create_one() {
        let dir = scratch_dir("no_key");
        assert!(open(
            &dir,
            "v1.00112233445566778899aabbccddeeff00112233445566778899"
        )
        .is_err());
        assert!(!dir.join(KEY_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
