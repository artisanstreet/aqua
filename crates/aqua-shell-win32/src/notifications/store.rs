use super::NotificationError;
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const DEFAULT_TTL_SECS: u64 = 7 * 24 * 60 * 60;
const MAX_PERSISTED_ENTRIES: usize = 256;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct ActiveEntry<T> {
    pub(crate) generation: u64,
    pub(crate) token: String,
    pub(crate) actions: HashSet<String>,
    pub(crate) toast: T,
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn generate_token() -> Result<String, NotificationError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| NotificationError::Native(error.to_string()))?;
    Ok(hex_encode(&bytes))
}

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    std::hint::black_box(diff) == 0
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn remove_current<T>(
    active: &Arc<Mutex<HashMap<String, ActiveEntry<T>>>>,
    tag: &str,
    generation: u64,
) -> bool {
    let removed = {
        let mut active = active.lock().unwrap_or_else(|error| error.into_inner());
        if active
            .get(tag)
            .is_some_and(|entry| entry.generation == generation)
        {
            active.remove(tag)
        } else {
            None
        }
    };
    let matched = removed.is_some();
    drop(removed);
    matched
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn claim_activation<T>(
    active: &Arc<Mutex<HashMap<String, ActiveEntry<T>>>>,
    tag: &str,
    token: &str,
    action_id: Option<&str>,
) -> bool {
    let removed = {
        let mut active = active.lock().unwrap_or_else(|error| error.into_inner());
        let valid = active.get(tag).is_some_and(|entry| {
            constant_time_eq(entry.token.as_bytes(), token.as_bytes())
                && action_id.is_none_or(|id| entry.actions.contains(id))
        });
        if valid {
            active.remove(tag)
        } else {
            None
        }
    };
    let matched = removed.is_some();
    drop(removed);
    matched
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PersistedEntry {
    expires_at: u64,
    token: String,
    actions: HashSet<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct TokenStore {
    path: PathBuf,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl TokenStore {
    #[cfg(test)]
    pub(crate) fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub(crate) fn for_identifier(identifier: &str) -> Self {
        Self {
            path: default_store_dir().join(store_filename(identifier)),
        }
    }

    #[cfg(test)]
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    fn lock(&self) -> std::io::Result<fs::File> {
        if let Some(parent) = self.path.parent() {
            create_private_dir(parent)?;
        }
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.path.with_extension("lock"))?;
        file.lock()?;
        Ok(file)
    }

    pub(crate) fn record(
        &self,
        tag: &str,
        token: &str,
        actions: &HashSet<String>,
        now: u64,
        ttl_secs: u64,
    ) -> std::io::Result<()> {
        let _lock = self.lock()?;
        let mut entries = self.load_entries(now);
        entries.insert(
            tag.to_owned(),
            PersistedEntry {
                expires_at: now.saturating_add(ttl_secs),
                token: token.to_owned(),
                actions: actions.clone(),
            },
        );
        while entries.len() > MAX_PERSISTED_ENTRIES {
            if let Some(oldest_tag) = entries
                .iter()
                .min_by_key(|(_, entry)| entry.expires_at)
                .map(|(tag, _)| tag.clone())
            {
                entries.remove(&oldest_tag);
            } else {
                break;
            }
        }
        self.write_entries(&entries)
    }

    pub(crate) fn remove_tag(&self, tag: &str, now: u64) -> std::io::Result<()> {
        let _lock = self.lock()?;
        let mut entries = self.load_entries(now);
        entries.remove(tag);
        self.write_entries(&entries)
    }

    pub(crate) fn remove_token(&self, tag: &str, token: &str, now: u64) -> std::io::Result<()> {
        let _lock = self.lock()?;
        let mut entries = self.load_entries(now);
        if entries
            .get(tag)
            .is_some_and(|entry| constant_time_eq(entry.token.as_bytes(), token.as_bytes()))
        {
            entries.remove(tag);
        }
        self.write_entries(&entries)
    }

    pub(crate) fn verify_and_consume(
        &self,
        tag: &str,
        token: &str,
        action_id: Option<&str>,
        now: u64,
    ) -> bool {
        let Ok(_lock) = self.lock() else { return false };
        let (mut entries, pruned) = self.load_entries_with_pruned(now);
        let valid = entries.get(tag).is_some_and(|entry| {
            constant_time_eq(entry.token.as_bytes(), token.as_bytes())
                && action_id.is_none_or(|id| entry.actions.contains(id))
        });
        if valid {
            entries.remove(tag);
            self.write_entries(&entries).is_ok()
        } else {
            if pruned {
                let _ = self.write_entries(&entries);
            }
            false
        }
    }

    fn load_entries(&self, now: u64) -> HashMap<String, PersistedEntry> {
        self.load_entries_with_pruned(now).0
    }

    fn load_entries_with_pruned(&self, now: u64) -> (HashMap<String, PersistedEntry>, bool) {
        let Ok(content) = fs::read_to_string(&self.path) else {
            return (HashMap::new(), false);
        };
        let mut entries = HashMap::new();
        let mut pruned = false;
        for line in content.lines() {
            if line.is_empty() {
                continue;
            }
            let Some((tag, entry)) = parse_line(line) else {
                pruned = true;
                continue;
            };
            if entry.expires_at <= now {
                pruned = true;
                continue;
            }
            entries.insert(tag, entry);
        }
        (entries, pruned)
    }

    fn write_entries(&self, entries: &HashMap<String, PersistedEntry>) -> std::io::Result<()> {
        if entries.is_empty() {
            match fs::remove_file(&self.path) {
                Ok(()) => return Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(error) => return Err(error),
            }
        }
        if let Some(parent) = self.path.parent() {
            create_private_dir(parent)?;
        }
        let mut serialized = String::new();
        for (tag, entry) in entries {
            serialized.push_str(&format_line(tag, entry));
            serialized.push('\n');
        }
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let file_name = self
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("tokens");
        let temp_path = self
            .path
            .with_file_name(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));
        let mut file = create_private_file(&temp_path)?;
        file.write_all(serialized.as_bytes())?;
        file.sync_all()?;
        drop(file);
        if let Err(error) = fs::rename(&temp_path, &self.path) {
            let _ = fs::remove_file(&temp_path);
            return Err(error);
        }
        Ok(())
    }
}

fn default_store_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("Aqua").join("notifications")
}

pub(crate) fn store_filename(identifier: &str) -> String {
    // 128-bit FNV-1a produces a fixed 32-char lowercase hex filename, preventing
    // path traversal from untrusted activation URLs while staying deterministic.
    const OFFSET_BASIS: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
    let mut hash = OFFSET_BASIS;
    for byte in identifier.as_bytes() {
        hash ^= u128::from(*byte);
        hash = hash.wrapping_mul(PRIME);
    }
    format!("{hash:032x}.tokens")
}

fn create_private_dir(path: &Path) -> std::io::Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn create_private_file(path: &Path) -> std::io::Result<fs::File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

fn format_line(tag: &str, entry: &PersistedEntry) -> String {
    let mut actions: Vec<String> = entry
        .actions
        .iter()
        .map(|action| hex_encode(action.as_bytes()))
        .collect();
    actions.sort();
    format!(
        "{}\t{}\t{}\t{}",
        entry.expires_at,
        hex_encode(entry.token.as_bytes()),
        hex_encode(tag.as_bytes()),
        actions.join(","),
    )
}

fn parse_line(line: &str) -> Option<(String, PersistedEntry)> {
    let mut parts = line.split('\t');
    let expires_at: u64 = parts.next()?.parse().ok()?;
    let token = String::from_utf8(hex_decode(parts.next()?)?).ok()?;
    let tag = String::from_utf8(hex_decode(parts.next()?)?).ok()?;
    let actions_raw = parts.next()?;
    if parts.next().is_some() || token.is_empty() || tag.is_empty() {
        return None;
    }
    let mut actions = HashSet::new();
    if !actions_raw.is_empty() {
        for encoded in actions_raw.split(',') {
            let decoded = String::from_utf8(hex_decode(encoded)?).ok()?;
            if decoded.is_empty() {
                return None;
            }
            actions.insert(decoded);
        }
    }
    Some((
        tag,
        PersistedEntry {
            expires_at,
            token,
            actions,
        },
    ))
}

fn hex_encode(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

fn hex_decode(text: &str) -> Option<Vec<u8>> {
    let (chunks, remainder) = text.as_bytes().as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(chunks.len());
    for &[hi, lo] in chunks {
        let hi = hex_nibble(hi)?;
        let lo = hex_nibble(lo)?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
#[path = "../../tests/notifications/native.rs"]
mod tests;
