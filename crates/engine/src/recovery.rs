//! Crash recovery (PowerPoint's AutoRecover): unsaved changes of every open presentation are
//! written to a recovery folder (`file.recovery.save`, called on a timer by the app and after a
//! command panics); saving or closing a presentation removes its entry; after a crash
//! `file.recovery.open` reopens what was left there as unsaved presentations that remember where
//! they were saved.
//!
//! An entry is `<uid>.deckcraft` (the presentation) plus `<uid>.json` (`{"path", "title",
//! "saved", "owner"}`: the original file, the title, when it was written (Unix seconds) and the
//! instance that owns it), written last. `<uid>.opening` is there while an entry is opened and drawn
//! for the first time ([`mark`]): one that ends the app each time is left alone after [`TRIES`], until the
//! person asks for it.
//!
//! Several instances share the folder. Document uids are unique across processes, each instance
//! holds a lock on `owner-<instance>.lock` while it runs, and `file.recovery.open` leaves alone
//! the entries of an instance whose lock is still held; `file.recovery.discard` too. Opening an entry
//! doesn't delete it: the recovered presentation keeps the entry's uid, so the snapshot stays on disk
//! until the next recovery save replaces it or a save of the presentation removes it.
//!
//! The entries of one presentation are written by the clock, on the thread of the interface, and by the
//! end of the system's session, on another ([`write`] takes what [`Unsaved`] gathered). Whichever
//! gathered last wins, and a presentation saved or closed meanwhile gets no entry from either.

use std::collections::HashMap;
use std::fs::File;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use localslides_model::Presentation;

use serde_json::{Value, json};

use crate::{DocState, EngineError, Result, Session};

/// The platform's per-user recovery folder.
pub fn default_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") {
        return home.map(|h| h.join("Library/Application Support/LocalSlides/Recovery"));
    }
    if cfg!(target_os = "windows") {
        return std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("LocalSlides").join("Recovery"));
    }
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| home.map(|h| h.join(".local/share"))).map(|d| d.join("localslides/recovery"))
}

/// Uids and instance ids stay below 2^53 so they survive JSON numbers read as `f64`.
pub(crate) const UID_MASK: u64 = (1 << 53) - 1;

/// This process's random id, with the low 24 bits clear so its document uids (id + counter) don't
/// run into another instance's.
pub fn instance_id() -> u64 {
    static ID: OnceLock<u64> = OnceLock::new();
    *ID.get_or_init(|| {
        use std::hash::{BuildHasher, Hasher};
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u32(std::process::id());
        if let Ok(d) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
            h.write_u128(d.as_nanos());
        }
        // Never 0: old entries are numbered from 1.
        ((h.finish() & UID_MASK) & !0xFF_FFFF).max(1 << 24)
    })
}

fn lock_path(dir: &Path, owner: u64) -> PathBuf {
    dir.join(format!("owner-{owner}.lock"))
}

/// Hold this instance's lock in `dir` for the rest of the process (once per folder).
fn claim_dir(dir: &Path) {
    static HELD: Mutex<Vec<(PathBuf, File)>> = Mutex::new(Vec::new());
    let Ok(mut held) = HELD.lock() else { return };
    if held.iter().any(|(d, _)| d == dir) {
        return;
    }
    let path = lock_path(dir, instance_id());
    match File::create(&path).and_then(|f| f.try_lock().map(|()| f).map_err(std::io::Error::other)) {
        Ok(f) => held.push((dir.to_path_buf(), f)),
        Err(e) => log::warn!("recovery: could not lock {}: {e}", path.display()),
    }
}

/// The instance an entry belongs to. One whose metadata is missing, being written right now or damaged is
/// still told by its uid ([`instance_id`] plus a counter).
fn owner_of(uid: u64, meta: &Value) -> u64 {
    meta.get("owner").and_then(Value::as_u64).unwrap_or(uid & !0xFF_FFFF)
}

/// Whether another running instance holds `owner`'s lock in `dir`.
fn owner_alive(dir: &Path, owner: u64) -> bool {
    let Ok(f) = File::open(lock_path(dir, owner)) else { return false };
    matches!(f.try_lock(), Err(std::fs::TryLockError::WouldBlock))
}

/// Write `bytes` to a temporary file for `path`, to be renamed to it: a crash never leaves it torn. The
/// name is of this write alone, as two threads may write the same entry.
fn write_temporary(path: &Path, bytes: &[u8]) -> Result<PathBuf> {
    use std::io::Write;
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = path.with_file_name(format!("{name}.{}-{}.tmp", instance_id(), COUNT.fetch_add(1, Ordering::Relaxed)));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp).map_err(|e| EngineError::Other(format!("{}: {e}", tmp.display())))?;
    file.write_all(bytes).and_then(|()| file.sync_all()).map_err(|e| {
        remove(&tmp);
        EngineError::Other(format!("{}: {e}", tmp.display()))
    })?;
    Ok(tmp)
}

/// Put the temporary file `tmp` in the place of `path`.
fn rename(tmp: &Path, path: &Path) -> Result<()> {
    std::fs::rename(tmp, path).map_err(|e| {
        remove(tmp);
        EngineError::Other(format!("{}: {e}", path.display()))
    })
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    rename(&write_temporary(path, bytes)?, path)
}

/// Delete `path`, if it is there.
fn remove(path: &Path) {
    if let Err(e) = std::fs::remove_file(path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("recovery: {} stays behind: {e}", path.display());
    }
}

/// Presentations reopened per start; the rest stay on disk for the next one, so a folder
/// full of entries can't stall start-up.
pub const MAX_REOPEN: usize = 32;
/// Largest entry read back.
const MAX_ENTRY_BYTES: u64 = 2 << 30;
const MAX_META_BYTES: u64 = 64 << 10;

/// `p` as bytes when it's a regular file no bigger than `max`: reading a FIFO left where an
/// entry belongs would block start-up forever.
fn read_regular(p: &Path, max: u64) -> Option<Vec<u8>> {
    let m = std::fs::metadata(p).ok()?;
    (m.is_file() && m.len() <= max).then(|| std::fs::read(p).ok()).flatten()
}

fn files(dir: &Path, uid: u64) -> (PathBuf, PathBuf) {
    (dir.join(format!("{uid}.deckcraft")), dir.join(format!("{uid}.json")))
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// A presentation with changes that are not in its file, as they are at one moment: cheap to gather (the
/// document is shared, not copied), and written later by any thread.
#[derive(Clone, Debug)]
pub struct Unsaved {
    pub uid: u64,
    doc: Arc<Presentation>,
    path: Option<String>,
    title: String,
    /// What the person typed that is in no command yet, as the commands that put it in the document. They
    /// run on the copy alone.
    typed: Vec<(String, Value)>,
    turn: u64,
}

/// What the entries of this process hold, and who wrote them last.
#[derive(Default)]
struct Turn {
    /// The newest write or discard: an older [`Unsaved`] comes too late.
    last: u64,
    written: Option<Unsaved>,
}

type Turns = HashMap<(PathBuf, u64), Turn>;

fn turns() -> MutexGuard<'static, Turns> {
    static TURNS: OnceLock<Mutex<Turns>> = OnceLock::new();
    // Nothing is left half done under the lock.
    TURNS.get_or_init(Mutex::default).lock().unwrap_or_else(PoisonError::into_inner)
}

fn next_turn() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Unsaved {
    /// `d` as it is now, with the text in `typed` still to be put in it. `None` when there is nothing to
    /// lose.
    pub fn of(d: &DocState, typed: Vec<(String, Value)>) -> Option<Self> {
        (d.is_dirty() || !typed.is_empty()).then(|| Self {
            uid: d.uid,
            doc: Arc::clone(&d.doc),
            path: d.path.clone(),
            title: d.title(),
            typed,
            turn: next_turn(),
        })
    }

    /// Roughly how many bytes the copy takes to write: the media, and what a slide without any comes to.
    pub fn weight(&self) -> usize {
        let media: usize = self.doc.media.iter().map(|item| item.data.len()).sum();
        media.saturating_add(self.doc.slides.len().saturating_mul(10_000))
    }

    fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.doc, &other.doc) && self.typed == other.typed && self.path == other.path && self.title == other.title
    }

    /// The presentation as a file, with the typed text in it. What a command can't put there is left out, and
    /// logged by its name alone.
    fn bytes(&self) -> Result<Vec<u8>> {
        let doc = if self.typed.is_empty() {
            Arc::clone(&self.doc)
        } else {
            let mut state = DocState::new(Presentation::default(), None, String::new());
            state.doc = Arc::clone(&self.doc);
            let mut copy = Session::new();
            copy.add_document(state);
            for (command, params) in &self.typed {
                if let Err(e) = copy.execute(command, params) {
                    log::warn!("recovery: text being typed is not in the copy ({command}: {e})");
                }
            }
            Arc::clone(&copy.doc()?.doc)
        };
        localslides_format::save(&doc).map_err(|e| EngineError::Other(e.to_string()))
    }
}

/// Write the entry of `work` in `dir`, unless it is there already or a newer one, a save or a close came
/// first. A panic in the writer is an error of this entry alone.
pub fn write(dir: &Path, work: &Unsaved) -> Result<()> {
    let key = (dir.to_path_buf(), work.uid);
    let (doc, meta) = files(dir, work.uid);
    let done = |turns: &Turns| {
        turns.get(&key).is_some_and(|turn| turn.last > work.turn || turn.written.as_ref().is_some_and(|w| w.same(work)) && doc.exists())
    };
    if done(&turns()) {
        return Ok(());
    }
    std::fs::create_dir_all(dir).map_err(|e| EngineError::Other(format!("{}: {e}", dir.display())))?;
    claim_dir(dir);
    let bytes = catch_unwind(AssertUnwindSafe(|| work.bytes()))
        .unwrap_or_else(|_| Err(EngineError::Other(format!("“{}” could not be written: internal error", work.title))))?;
    let tmp = write_temporary(&doc, &bytes)?;
    // From here to the end no discard comes in between.
    let mut turns = turns();
    if done(&turns) {
        remove(&tmp);
        return Ok(());
    }
    rename(&tmp, &doc)?;
    let m = json!({"path": work.path, "title": work.title, "saved": now_secs(), "owner": instance_id()});
    write_atomic(&meta, m.to_string().as_bytes())?;
    turns.insert(key, Turn { last: work.turn, written: Some(work.clone()) });
    Ok(())
}

/// Remove a presentation's recovery entry (it was saved or closed), one still being written included.
pub fn discard(dir: &Path, uid: u64) {
    let mut turns = turns();
    turns.insert((dir.to_path_buf(), uid), Turn { last: next_turn(), written: None });
    let (d, m) = files(dir, uid);
    remove(&d);
    remove(&m);
    remove(&opening(dir, uid));
}

/// [`discard`] for an entry the caller names: one that belongs to another running instance stays.
pub fn discard_entry(dir: &Path, uid: u64) -> Result<()> {
    let (_, meta) = files(dir, uid);
    let owner = owner_of(uid, &read_meta(&meta));
    if owner != instance_id() && owner_alive(dir, owner) {
        return Err(EngineError::Other("another running Local Slides has this presentation open".into()));
    }
    discard(dir, uid);
    Ok(())
}

/// Write entries for the unsaved presentations (and drop those of saved ones). Returns how many are
/// there. One that can't be written doesn't stop the others: the first error is returned at the end.
pub fn save(s: &Session, dir: &Path) -> Result<usize> {
    let mut n = 0;
    let mut failed = None;
    for d in s.documents() {
        let Some(work) = Unsaved::of(d, Vec::new()) else {
            discard(dir, d.uid);
            continue;
        };
        match write(dir, &work) {
            Ok(()) => n += 1,
            Err(e) => {
                failed.get_or_insert(e);
            }
        }
    }
    failed.map_or(Ok(n), Err)
}

/// The metadata in `path`. It is a file on disk: anything but an object (corrupt, hand-edited) counts as
/// none.
fn read_meta(path: &Path) -> Value {
    let meta = read_regular(path, MAX_META_BYTES).and_then(|t| serde_json::from_slice::<Value>(&t).ok());
    meta.filter(Value::is_object).unwrap_or(json!({}))
}

/// Entries in `dir`: (uid, metadata).
pub fn list(dir: &Path) -> Vec<(u64, Value)> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().and_then(std::ffi::OsStr::to_str) != Some("deckcraft") {
            continue;
        }
        if !std::fs::metadata(&p).is_ok_and(|m| m.is_file()) {
            continue;
        }
        let Some(uid) = p.file_stem().and_then(std::ffi::OsStr::to_str).and_then(|s| s.parse::<u64>().ok()) else { continue };
        out.push((uid, read_meta(&p.with_extension("json"))));
    }
    out.sort_by_key(|e| e.0);
    out
}

/// An entry that no running instance has open.
#[derive(Clone, Debug)]
pub struct Waiting {
    pub uid: u64,
    /// The presentation's title; empty when the entry doesn't say.
    pub title: String,
    /// The entry's presentation file.
    pub file: PathBuf,
    /// How many starts in a row ended while they opened it, or drew it for the first time.
    pub tries: u32,
}

/// After this many tries an entry is no longer opened by itself.
pub const TRIES: u32 = 2;

fn opening(dir: &Path, uid: u64) -> PathBuf {
    dir.join(format!("{uid}.opening"))
}

fn tries(dir: &Path, uid: u64) -> u32 {
    let file = opening(dir, uid);
    if !file.exists() {
        return 0;
    }
    // One that says nothing was there all the same.
    read_regular(&file, 16).and_then(|t| std::str::from_utf8(&t).ok()?.trim().parse().ok()).unwrap_or(1)
}

/// Note that `tries` starts did not get past the entry `uid`.
pub fn mark(dir: &Path, uid: u64, tries: u32) {
    let file = opening(dir, uid);
    if tries == 0 {
        remove(&file);
    } else if let Err(e) = write_atomic(&file, tries.to_string().as_bytes()) {
        log::warn!("recovery: {e}");
    }
}

/// The entries left by instances that are no longer running and not open in `s`, the newest first.
pub fn waiting(s: &Session, dir: &Path) -> Vec<Waiting> {
    let me = instance_id();
    let mut entries = list(dir);
    entries.sort_by_key(|(uid, meta)| std::cmp::Reverse((meta.get("saved").and_then(Value::as_u64).unwrap_or(0), *uid)));
    entries.retain(|(uid, meta)| {
        let owner = owner_of(*uid, meta);
        s.documents().iter().all(|d| d.uid != *uid) && (owner == me || !owner_alive(dir, owner))
    });
    let title = |meta: &Value| meta.get("title").and_then(Value::as_str).unwrap_or_default().to_string();
    entries.into_iter().map(|(uid, meta)| Waiting { uid, title: title(&meta), file: files(dir, uid).0, tries: tries(dir, uid) }).collect()
}

/// Makes this instance the one that has the entry `uid`, before it is marked or read. `false` when another
/// running instance has it: two that start together must not both open it.
pub fn take(dir: &Path, uid: u64) -> bool {
    let me = instance_id();
    let (_, meta_path) = files(dir, uid);
    let _turn = claiming(dir);
    let mut meta = read_meta(&meta_path);
    let owner = owner_of(uid, &meta);
    if owner != me && owner_alive(dir, owner) {
        return false;
    }
    claim_dir(dir);
    if let Some(o) = meta.as_object_mut() {
        o.insert("owner".into(), json!(me));
    }
    if let Err(e) = write_atomic(&meta_path, meta.to_string().as_bytes()) {
        log::warn!("recovery: {e}");
    }
    true
}

/// Open one entry as an unsaved presentation, and return its index. It stays on disk, now owned by this
/// instance ([`take`]): the presentation keeps the entry's uid, so the next recovery save replaces the snapshot
/// and saving or closing it removes it. An error leaves the entry where it is. `None` when another instance
/// has it.
pub fn open_entry(s: &mut Session, dir: &Path, uid: u64) -> Result<Option<usize>> {
    if !take(dir, uid) {
        return Ok(None);
    }
    let (doc, meta_path) = files(dir, uid);
    let meta = read_meta(&meta_path);
    let bytes = read_regular(&doc, MAX_ENTRY_BYTES).ok_or_else(|| EngineError::Other("it can't be read".into()))?;
    let mut d = localslides_format::load(&bytes).map_err(|e| EngineError::Other(e.to_string()))?;
    localslides_format::repair(&mut d);
    let path = meta.get("path").and_then(Value::as_str).map(str::to_string);
    let title = meta.get("title").and_then(Value::as_str).filter(|t| !t.is_empty()).unwrap_or("Presentation").to_string();
    // Recovered before, and written again since.
    let title = title.strip_suffix(" (Recovered)").unwrap_or(&title);
    let mut st = DocState::new(d, path, format!("{title} (Recovered)"));
    st.uid = uid;
    // Unsaved: the copy on disk (if any) is older than what was recovered.
    st.saved_doc = Arc::new((*st.doc).clone());
    st.revision += 1;
    Ok(Some(s.add_document(st)))
}

/// Holds the turn to take entries over, until dropped. Without one after a moment, or where files can't be
/// locked, the entries are taken all the same.
fn claiming(dir: &Path) -> Option<File> {
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("claim.lock")).ok()?;
    let until = Instant::now() + Duration::from_secs(2);
    loop {
        match file.try_lock() {
            Ok(()) => return Some(file),
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < until => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => return None,
        }
    }
}

/// Reopen the entries left by instances that are no longer running as unsaved presentations ([`open_entry`]):
/// what the person asks for with File ▸ Open ▸ Recover Unsaved Presentations. The app's own start does it in its
/// own way, and leaves alone those that ended it [`TRIES`] times.
///
/// Here they are tried again, as something else may have ended the app (a driver, the power): the ones with the
/// fewest tries first, and each alone, so a bad one never takes a good one with it. Only when nothing else opened,
/// that is: the next call has the next one, unless the app goes on by itself from [`Session::recovered`]. The
/// tries stay counted until the app has drawn it.
///
/// Entries of a running instance, unreadable ones and those already open here are left alone. Returns the opened
/// documents' indices, at most [`MAX_REOPEN`], the newest first.
pub fn open(s: &mut Session, dir: &Path) -> Result<Vec<usize>> {
    let mut opened = Vec::new();
    let mut entries = waiting(s, dir);
    entries.sort_by_key(|entry| entry.tries);
    for entry in entries {
        if opened.len() >= MAX_REOPEN || entry.tries > 0 && !opened.is_empty() {
            break;
        }
        if !take(dir, entry.uid) {
            continue;
        }
        mark(dir, entry.uid, entry.tries.saturating_add(1));
        match open_entry(s, dir, entry.uid) {
            Ok(i) => {
                mark(dir, entry.uid, entry.tries);
                opened.extend(i);
                s.recovered.push((entry.uid, entry.tries));
            }
            Err(e) => {
                mark(dir, entry.uid, 0);
                log::warn!("recovery: {} is not opened, and stays there: {e}", entry.file.display());
            }
        }
    }
    tidy(dir);
    Ok(opened)
}

/// Delete what instances that are no longer running left without use: their lock files, the files they were still
/// writing, and what is said of an entry whose presentation somebody deleted.
pub fn tidy(dir: &Path) {
    let me = instance_id();
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name();
        let Some(name) = name.to_str() else { continue };
        let lock = name.strip_prefix("owner-").and_then(|n| n.strip_suffix(".lock"));
        // `<uid>.<ext>.<instance>-<count>.tmp`
        let unfinished = name.strip_suffix(".tmp").and_then(|n| n.rsplit('.').next()?.split_once('-')).map(|(owner, _)| owner);
        // `<uid>.json`, `<uid>.opening`: the presentation is written before them.
        let about = name.strip_suffix(".json").or(name.strip_suffix(".opening")).and_then(|uid| uid.parse::<u64>().ok());
        let alone = about.map(|uid| (uid, files(dir, uid))).filter(|(_, (doc, _))| !doc.exists());
        let owner = match alone {
            Some((uid, (_, meta))) => Some(owner_of(uid, &read_meta(&meta))),
            None => lock.or(unfinished).and_then(|n| n.parse::<u64>().ok()),
        };
        if owner.is_some_and(|owner| owner != me && !owner_alive(dir, owner)) {
            remove(&e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("localslides-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn instance_identity_is_stable_nonzero_and_json_safe() {
        let id = instance_id();
        assert_eq!(instance_id(), id);
        assert!(id != 0 && id <= UID_MASK);
        assert_eq!(id & 0xFF_FFFF, 0);
        let encoded = serde_json::to_value(id).unwrap();
        assert_eq!(encoded.as_f64().unwrap() as u64, id);
    }

    #[test]
    fn recovers_unsaved_presentations() {
        let dir = temp("recovery");
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        s.execute("file.new", &json!({})).unwrap();
        // Only the edited presentation is written.
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        assert_eq!(save(&s, &dir).unwrap(), 1);
        assert_eq!(list(&dir).len(), 1);
        // "Crash": a new session reopens it, unsaved, with its slides.
        let mut s2 = Session::new();
        assert_eq!(open(&mut s2, &dir).unwrap().len(), 1);
        let st = s2.doc().unwrap();
        assert!(st.is_dirty());
        assert_eq!(st.doc.slides.len(), 2);
        assert!(st.title().ends_with("(Recovered)"));
        assert_eq!(list(&dir).len(), 1, "the snapshot stays until it is replaced or saved");
        // A second "crash" before any checkpoint: the presentation is recovered again.
        let mut s3 = Session::new();
        assert_eq!(open(&mut s3, &dir).unwrap().len(), 1);
        assert_eq!(s3.doc().unwrap().doc.slides.len(), 2);
        // Opening again in the same session doesn't duplicate it.
        assert!(open(&mut s3, &dir).unwrap().is_empty());
        // Saving the recovered presentation drops the entry.
        s3.recovery_dir = Some(dir.clone());
        let path = dir.join("saved.deckcraft");
        s3.execute("file.saveAs", &json!({"path": path.to_string_lossy()})).unwrap();
        assert!(list(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn uids_are_unique_beyond_this_process() {
        let a = DocState::new(Default::default(), None, "a".into());
        let b = DocState::new(Default::default(), None, "b".into());
        assert_ne!(a.uid, b.uid);
        // Not the small per-process numbers every instance used to start from.
        assert!(a.uid >= 1 << 24 && a.uid <= UID_MASK);
    }

    #[test]
    fn another_running_instance_keeps_its_entries() {
        let dir = temp("recovery-shared");
        std::fs::create_dir_all(&dir).unwrap();
        // Another instance (its own owner id and uid, its lock held) has an unsaved presentation.
        let other = instance_id() ^ (1 << 40);
        let lock = File::create(lock_path(&dir, other)).unwrap();
        lock.try_lock().unwrap();
        let mut o = Session::new();
        o.execute("file.new", &json!({})).unwrap();
        o.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        let bytes = localslides_format::save(&o.doc().unwrap().doc).unwrap();
        let uid = other + 5;
        let (d, m) = files(&dir, uid);
        std::fs::write(&d, bytes).unwrap();
        std::fs::write(&m, json!({"title": "Theirs", "owner": other}).to_string()).unwrap();
        // This instance saving its clean and dirty presentations leaves that entry alone...
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        s.execute("file.new", &json!({})).unwrap();
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        assert_eq!(save(&s, &dir).unwrap(), 1);
        assert!(list(&dir).iter().any(|e| e.0 == uid));
        // ...and a recovery open here skips it while its owner runs.
        let mut s2 = Session::new();
        let opened = open(&mut s2, &dir).unwrap();
        assert!(s2.documents().iter().all(|d| d.uid != uid), "{opened:?}");
        assert!(lock_path(&dir, other).exists(), "a live owner's lock stays");
        // Once the owner is gone, its entry is recovered and its lock file cleaned up. Unlock
        // rather than only drop: a child spawned meanwhile by a parallel test (mkfifo) shares the
        // open file and would keep the lock held until it execs.
        lock.unlock().unwrap();
        drop(lock);
        let mut s3 = Session::new();
        open(&mut s3, &dir).unwrap();
        assert!(s3.documents().iter().any(|d| d.uid == uid && d.title().starts_with("Theirs")));
        assert!(!lock_path(&dir, other).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A session with `n` changed presentations.
    fn changed(n: usize) -> Session {
        let mut s = Session::new();
        for _ in 0..n {
            s.execute("file.new", &json!({})).unwrap();
            s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        }
        s
    }

    /// "Don't Save" threw away every copy in the folder: those of the other windows of the app running
    /// beside this one, and those of a start that failed, which nobody had seen.
    #[test]
    fn a_discard_takes_only_the_copies_of_the_presentations_open_here() {
        let dir = temp("recovery-discard");
        let mut s = changed(2);
        s.recovery_dir = Some(dir.clone());
        save(&s, &dir).unwrap();
        let other = instance_id() ^ (1 << 40);
        let lock = File::create(lock_path(&dir, other)).unwrap();
        lock.try_lock().unwrap();
        let bytes = std::fs::read(files(&dir, s.doc().unwrap().uid).0).unwrap();
        let (live, unseen) = (other + 5, (instance_id() ^ (1 << 41)) + 6);
        for uid in [live, unseen] {
            // No metadata: a copy being written has none yet, and its uid still says whose it is.
            std::fs::write(files(&dir, uid).0, &bytes).unwrap();
        }
        s.execute("file.recovery.discard", &json!({})).unwrap();
        let mut left: Vec<_> = list(&dir).into_iter().map(|(uid, _)| uid).collect();
        left.sort_unstable();
        let mut others = [live, unseen];
        others.sort_unstable();
        assert_eq!(left, others);
        assert!(s.execute("file.recovery.discard", &json!({"uid": live})).is_err(), "it is open elsewhere");
        s.execute("file.recovery.discard", &json!({"uid": unseen})).unwrap();
        assert_eq!(list(&dir).len(), 1);
        lock.unlock().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The thread that writes at the end of the session may be late: the presentation was saved, closed or
    /// written again meanwhile.
    #[test]
    fn a_late_copy_does_not_come_back_nor_replace_a_newer_one() {
        let dir = temp("recovery-late");
        let mut s = changed(1);
        let uid = s.doc().unwrap().uid;
        let slides = |dir: &Path| localslides_format::load(&std::fs::read(files(dir, uid).0).unwrap()).unwrap().slides.len();
        let old = Unsaved::of(s.doc().unwrap(), Vec::new()).unwrap();
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        save(&s, &dir).unwrap();
        write(&dir, &old).unwrap();
        assert_eq!(slides(&dir), 3, "the newer one stays");
        let late = Unsaved::of(s.doc().unwrap(), Vec::new()).unwrap();
        discard(&dir, uid);
        write(&dir, &late).unwrap();
        assert!(list(&dir).is_empty(), "it was saved or closed");
        // The next change has a copy again, and the same one is not written twice.
        save(&s, &dir).unwrap();
        let written = std::fs::metadata(files(&dir, uid).0).unwrap().modified().unwrap();
        save(&s, &dir).unwrap();
        assert_eq!(std::fs::metadata(files(&dir, uid).0).unwrap().modified().unwrap(), written);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_copy_that_cannot_be_written_does_not_lose_the_others() {
        let dir = temp("recovery-one-fails");
        let s = changed(3);
        // A folder where the first one's file goes.
        std::fs::create_dir_all(files(&dir, s.documents()[0].uid).0.join("x")).unwrap();
        assert!(save(&s, &dir).is_err());
        let written = |i: usize| files(&dir, s.documents()[i].uid).1.exists();
        assert_eq!([written(0), written(1), written(2)], [false, true, true]);
        let unfinished = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "tmp")).count();
        assert_eq!(unfinished, 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Whatever stops the writing halfway, the presentation is there and opens: what is said of it comes last, and
    /// an entry without it is still an entry.
    #[test]
    fn the_presentation_is_written_before_what_is_said_of_it() {
        let dir = temp("recovery-halfway");
        let s = changed(1);
        let uid = s.doc().unwrap().uid;
        let (doc, meta) = files(&dir, uid);
        // A folder where the metadata goes: the writing stops there.
        std::fs::create_dir_all(meta.join("x")).unwrap();
        assert!(save(&s, &dir).is_err());
        assert!(doc.is_file());
        std::fs::remove_dir_all(&meta).unwrap();
        let mut next = Session::new();
        assert_eq!(open(&mut next, &dir).unwrap().len(), 1);
        assert_eq!(next.doc().unwrap().uid, uid);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Text that is in a field and in no command yet: in the copy, and not in the presentation.
    #[test]
    fn typed_text_goes_into_the_copy_alone() {
        let dir = temp("recovery-typed");
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        let before = Arc::clone(&s.doc().unwrap().doc);
        assert!(Unsaved::of(s.doc().unwrap(), Vec::new()).is_none(), "nothing to lose");
        let typed = vec![("no.such.command".to_string(), json!({})), ("file.properties".to_string(), json!({"title": "Typed"}))];
        write(&dir, &Unsaved::of(s.doc().unwrap(), typed).unwrap()).unwrap();
        let mut next = Session::new();
        assert_eq!(open(&mut next, &dir).unwrap().len(), 1);
        assert_eq!(next.doc().unwrap().doc.props.title, "Typed");
        assert!(Arc::ptr_eq(&s.doc().unwrap().doc, &before) && !s.doc().unwrap().is_dirty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// One that ended the app twice waits for the person, and what a dead instance was writing goes.
    #[test]
    fn an_entry_that_ended_the_app_is_left_alone() {
        let dir = temp("recovery-tries");
        let s = changed(2);
        save(&s, &dir).unwrap();
        let uid = s.documents()[0].uid;
        mark(&dir, uid, TRIES);
        let gone = instance_id() ^ (1 << 40);
        for owner in [gone, instance_id()] {
            std::fs::write(dir.join(format!("9.deckcraft.{owner}-3.tmp")), "x").unwrap();
        }
        // Said of a presentation that somebody deleted.
        let (deleted, ours) = (gone + 7, instance_id() + 0xFF_FFF0);
        for uid in [deleted, ours] {
            std::fs::write(files(&dir, uid).1, json!({"title": "Deleted"}).to_string()).unwrap();
            mark(&dir, uid, 1);
        }
        let mut next = Session::new();
        open(&mut next, &dir).unwrap();
        assert_eq!(next.documents().iter().map(|d| d.uid).collect::<Vec<_>>(), [s.documents()[1].uid]);
        let left = |uid| [files(&dir, uid).1.exists(), opening(&dir, uid).exists()];
        assert_eq!([left(deleted), left(ours)], [[false; 2], [true; 2]]);
        let mut waits: Vec<_> = waiting(&next, &dir).into_iter().map(|w| (w.uid, w.tries)).collect();
        assert_eq!(waits.pop(), Some((uid, TRIES)));
        assert!(waits.is_empty() && !dir.join(format!("9.deckcraft.{gone}-3.tmp")).exists());
        assert!(dir.join(format!("9.deckcraft.{}-3.tmp", instance_id())).exists(), "still being written");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The person asks for them: the ones that ended the app come too, one in each call, the least tried first,
    /// and none is forgiven for being read.
    #[test]
    fn the_entries_that_ended_the_app_open_one_at_a_time_when_asked() {
        let dir = temp("recovery-asked");
        let s = changed(4);
        save(&s, &dir).unwrap();
        let uids: Vec<_> = s.documents().iter().map(|d| d.uid).collect();
        mark(&dir, uids[0], TRIES + 1);
        mark(&dir, uids[1], TRIES);
        let mut next = Session::new();
        let mut call = || {
            open(&mut next, &dir).unwrap();
            std::mem::take(&mut next.recovered)
        };
        assert_eq!(call(), [(uids[3], 0), (uids[2], 0)]);
        assert_eq!(call(), [(uids[1], TRIES)]);
        assert_eq!(call(), [(uids[0], TRIES + 1)]);
        assert!(call().is_empty());
        assert_eq!(uids.iter().map(|uid| tries(&dir, *uid)).collect::<Vec<_>>(), [TRIES + 1, TRIES, 0, 0]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The instance that comes second leaves the entry and the note of its tries as the first one has them.
    #[test]
    fn an_entry_that_another_instance_took_keeps_its_mark() {
        let dir = temp("recovery-taken");
        let s = changed(1);
        save(&s, &dir).unwrap();
        let uid = s.doc().unwrap().uid;
        let before = waiting(&Session::new(), &dir);
        assert_eq!(before.len(), 1);
        // Between the look and the opening.
        let other = instance_id() ^ (1 << 40);
        let lock = File::create(lock_path(&dir, other)).unwrap();
        lock.try_lock().unwrap();
        std::fs::write(files(&dir, uid).1, json!({"owner": other}).to_string()).unwrap();
        mark(&dir, uid, 1);
        assert!(!take(&dir, uid));
        assert!(open_entry(&mut Session::new(), &dir, uid).unwrap().is_none());
        assert_eq!((tries(&dir, uid), owner_of(uid, &read_meta(&files(&dir, uid).1))), (1, other));
        lock.unlock().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Text alone is light, whatever the number of presentations; media is what takes time to write.
    #[test]
    fn a_presentation_with_media_weighs_more() {
        let s = changed(2);
        let mut heavy = Presentation::clone(&s.documents()[0].doc);
        let id = localslides_model::MediaId(heavy.next_id);
        let (name, content_type) = ("a.png".to_string(), "image/png".to_string());
        heavy.media.push(localslides_model::MediaItem { id, name, content_type, data: Arc::new(vec![0; 1 << 20]), link: None });
        let mut heavy = DocState::new(heavy, None, "Heavy".into());
        heavy.revision += 1;
        let weight = |d: &DocState| Unsaved::of(d, vec![("file.properties".into(), json!({}))]).unwrap().weight();
        assert!(weight(&heavy) > (1 << 20) && weight(&s.documents()[1]) < (1 << 20));
    }

    #[test]
    fn corrupt_entries_are_skipped() {
        let dir = temp("recovery-corrupt");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("7.deckcraft"), b"not a presentation").unwrap();
        std::fs::write(dir.join("7.json"), b"[1, 2]").unwrap();
        let mut s = Session::new();
        assert!(open(&mut s, &dir).unwrap().is_empty());
        s.recovery_dir = Some(dir.clone());
        let v = s.execute("file.recovery.list", &json!({})).unwrap();
        assert_eq!(v.as_array().map(Vec::len), Some(1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A FIFO where an entry or its metadata belongs is skipped rather than read (that blocked
    /// start-up forever), and a folder full of entries reopens only [`MAX_REOPEN`] per start.
    #[cfg(unix)]
    #[test]
    fn hostile_recovery_folders_dont_stall_start_up() {
        let dir = temp("recovery-hostile");
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        save(&s, &dir).unwrap();
        let (good, _) = files(&dir, s.doc().unwrap().uid);
        for i in 1..=(MAX_REOPEN as u64 + 3) {
            std::fs::copy(&good, dir.join(format!("{}.deckcraft", 100_000 + i))).unwrap();
        }
        for name in ["5.deckcraft", "6.json"] {
            let _ = std::process::Command::new("mkfifo").arg(dir.join(name)).status();
        }
        std::fs::write(dir.join("6.deckcraft"), std::fs::read(&good).unwrap()).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let d = dir.clone();
        std::thread::spawn(move || {
            let mut s2 = Session::new();
            let _ = tx.send(open(&mut s2, &d).map(|v| v.len()).unwrap_or(0));
        });
        let n = rx.recv_timeout(std::time::Duration::from_secs(60)).expect("recovery hung");
        assert_eq!(n, MAX_REOPEN);
        // Every entry stays on disk (main keeps snapshots until a newer save); the 32 opened plus
        // the rest that wait for the next start.
        assert_eq!(list(&dir).len(), MAX_REOPEN + 5, "the rest wait for the next start");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
