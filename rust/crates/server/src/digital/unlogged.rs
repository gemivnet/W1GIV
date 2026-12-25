//! A QSO WSJT-X logged that the log could not take (`src/features/unlogged.ts`). WSJT-X sends it only once, so it is
//! kept in memory and as ADIF in `unlogged.adi` (beside the log, or in the temporary folder when that disk is full),
//! also across a restart. The files are the TypeScript server's, byte for byte. There is no timer here: the hub calls
//! [`super::kept::retry_kept`] every 2 s while [`waiting`].

use super::lock;
use crate::state::AppState;
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, TryLockError};
use w1giv_core::adif::{AdifRecord, parse_adif};
use w1giv_core::records::sha1_hex;
use w1giv_core::wsjtx::unlogged as core;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Unlogged {
    pub rec: AdifRecord,
    pub instance: String,
    /// Why it was to be held for review.
    pub hold: Option<String>,
    /// It is held until their 73 (`kind: 'await73'`).
    pub await73: bool,
}

#[derive(Default)]
pub struct Kept {
    list: Vec<Unlogged>,
    loaded: bool,
    /// Files that are there and could not be read: never replaced or removed, and read again.
    unread: BTreeSet<PathBuf>,
}

/// Where the file may be for the log at `db`.
pub fn files(db: &Path) -> Vec<PathBuf> {
    let beside = db.parent().unwrap_or(Path::new(".")).join("unlogged.adi");
    let hash = sha1_hex(&db.to_string_lossy());
    let tmp = std::env::temp_dir().join(format!("w1giv-unlogged-{}.adi", &hash[..10]));
    vec![beside, tmp]
}

fn to_adif(u: &Unlogged) -> String {
    let mut rec = u.rec.clone();
    if u.await73 {
        rec.insert(core::KIND.into(), "await73".into());
    }
    core::to_adif(&core::Unlogged {
        rec,
        instance: u.instance.clone(),
        hold: u.hold.clone(),
    })
}

fn from_adif(mut rec: AdifRecord) -> Unlogged {
    let instance = rec.shift_remove("APP_W1GIV_FROM").unwrap_or_default();
    let hold = rec.shift_remove("APP_W1GIV_HOLD");
    let await73 = rec.shift_remove(core::KIND).as_deref() == Some("await73");
    Unlogged {
        rec,
        instance,
        hold,
        await73,
    }
}

fn same(a: &Unlogged, b: &Unlogged) -> bool {
    ["CALL", "QSO_DATE", "TIME_ON", "BAND"]
        .iter()
        .all(|k| a.rec.get(*k) == b.rec.get(*k))
}

fn read_file(k: &mut Kept, f: &Path) {
    match fs::read(f) {
        Ok(bytes) => {
            for r in parse_adif(&bytes).records {
                let u = from_adif(r);
                if !k.list.iter().any(|x| same(x, &u)) {
                    k.list.push(u);
                }
            }
            k.unread.remove(f);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            k.unread.remove(f);
        }
        Err(e) => {
            if k.unread.insert(f.to_path_buf()) {
                eprintln!("unlogged QSOs: {e}");
            }
        }
    }
}

fn load(k: &mut Kept, db: &Path) {
    if !k.loaded {
        k.loaded = true;
        for f in files(db) {
            read_file(k, &f);
        }
    }
}

/// Append with `write`; when that fails, cut the file back to what it was: half a record would spoil the next one.
fn append_or_undo(
    f: &Path,
    write: impl FnOnce(&mut File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    // a file whose size is not known is never cut
    let size = match fs::metadata(f) {
        Ok(m) => Some(m.len()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(0),
        Err(_) => None,
    };
    let done = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(f)
        .and_then(|mut file| write(&mut file));
    if done.is_err()
        && let Some(size) = size
        && let Ok(file) = OpenOptions::new().write(true).open(f)
    {
        let _ = file.set_len(size);
    }
    done
}

fn append(f: &Path, text: &str) -> std::io::Result<()> {
    append_or_undo(f, |file| file.write_all(text.as_bytes()))
}

/// `keepUnlogged`: keep one. Returns the file it is in, or None when it is only in memory.
pub fn keep(app: &AppState, db: &Path, u: Unlogged) -> Option<PathBuf> {
    let mut k = lock(&app.digital.unlogged);
    load(&mut k, db);
    let text = to_adif(&u);
    k.list.push(u);
    for f in files(db) {
        match append(&f, &text) {
            Ok(()) => return Some(f),
            Err(e) => eprintln!("{}: {e}", f.display()),
        }
    }
    None
}

/// `unloggedCount`.
pub fn count(app: &AppState, db: &Path) -> usize {
    let mut k = lock(&app.digital.unlogged);
    load(&mut k, db);
    k.list.len()
}

/// Whether there is something to try: a kept QSO, or a file that is still to be read.
pub fn waiting(app: &AppState, db: &Path) -> bool {
    let mut k = lock(&app.digital.unlogged);
    load(&mut k, db);
    !k.list.is_empty() || !k.unread.is_empty()
}

fn first(kept: &Mutex<Kept>) -> Option<Unlogged> {
    lock(kept).list.first().cloned()
}

/// Try them again, oldest first: `put` logs one and says whether the log took it. Stops at the first it does not.
/// Returns how many went in. Nothing is locked while `put` runs, so `keep` and `count` do not wait for it; while one
/// drain runs, another does nothing. Blocking.
pub fn drain(app: &AppState, db: &Path, mut put: impl FnMut(&Unlogged) -> bool) -> usize {
    let _one = match app.digital.draining.try_lock() {
        Ok(g) => g,
        Err(TryLockError::Poisoned(p)) => p.into_inner(),
        Err(TryLockError::WouldBlock) => return 0,
    };
    {
        let mut k = lock(&app.digital.unlogged);
        load(&mut k, db);
        for f in k.unread.clone() {
            read_file(&mut k, &f); // readable by now?
        }
    }
    let mut done = 0;
    while let Some(u) = first(&app.digital.unlogged) {
        if !put(&u) {
            break;
        }
        // only a drain takes from the front, and keeping adds at the back
        lock(&app.digital.unlogged).list.remove(0);
        done += 1;
    }
    if done > 0 {
        let k = lock(&app.digital.unlogged);
        if let Err(e) = rewrite(&k, db) {
            eprintln!("unlogged QSOs: {e}");
        }
    }
    done
}

/// What is left is written first: a crash here means a QSO is tried twice, and the log or the held list has it once.
fn rewrite(k: &Kept, db: &Path) -> std::io::Result<()> {
    let all = files(db);
    let Some((main, rest)) = all.split_first() else {
        return Ok(());
    };
    if k.unread.contains(main) {
        if !k.list.is_empty() {
            return Ok(()); // its QSOs are in no other place
        }
    } else if k.list.is_empty() {
        remove(main)?;
    } else {
        let new = PathBuf::from(format!("{}.new", main.display()));
        let text: String = k.list.iter().map(to_adif).collect();
        remove(&new)?;
        append(&new, &text)?;
        fs::rename(&new, main)?;
    }
    for f in rest.iter().filter(|f| !k.unread.contains(*f)) {
        remove(f)?;
    }
    Ok(())
}

fn remove(f: &Path) -> std::io::Result<()> {
    match fs::remove_file(f) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_a_record_is_cut_off_again() {
        let dir = std::env::temp_dir().join(format!("w1giv-half-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("unlogged.adi");
        append(&f, "<CALL:5>K1ABC<EOR>\n").unwrap();
        let out = append_or_undo(&f, |file| {
            file.write_all(b"<CALL:5>K2D")?;
            Err(std::io::Error::from(std::io::ErrorKind::StorageFull))
        });
        let text = fs::read_to_string(&f).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert!(out.is_err());
        assert_eq!(text, "<CALL:5>K1ABC<EOR>\n");
    }
}
