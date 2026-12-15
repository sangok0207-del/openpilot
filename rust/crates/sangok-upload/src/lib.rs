//! sangok: background upload of finished drive logs to the owner's own Carrot
//! upload server, native port of `openpilot/selfdrive/carrot/auto_upload.py`.
//!
//! Runs only when the Carrot Web upload server differs from the public
//! default. Finished segments (no *.lock, idle 90 s, younger than 3 days) are
//! sent oldest-first: qlog always, rlog only with /data/carrot_auto_upload_rlog.
use std::{collections::BTreeMap, fs, path::Path, time::SystemTime};

pub const STATE_PATH: &str = "/data/carrot_auto_upload.json";
pub const RLOG_FLAG_PATH: &str = "/data/carrot_auto_upload_rlog";
pub const SCAN_INTERVAL_S: u64 = 60;
pub const SEGMENT_IDLE_S: f64 = 90.;
pub const MAX_SEGMENT_AGE_S: f64 = 3. * 86400.;
pub const FILE_PAUSE_S: u64 = 2;
pub const MAX_BACKOFF_S: u64 = 600;
pub const QLOG_NAMES: &[&str] = &["qlog.zst", "qlog.bz2", "qlog"];
pub const RLOG_NAMES: &[&str] = &["rlog.zst", "rlog.bz2", "rlog"];

pub type State = BTreeMap<String, Vec<String>>;

/// `^[0-9A-Za-z-]+--[0-9A-Za-z-]+--\d+$`
#[must_use]
pub fn is_segment(name: &str) -> bool {
    let parts: Vec<&str> = name.split("--").collect();
    let word = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    // A '-' inside a part is allowed, so rejoin greedily: last part digits, the rest two words.
    if parts.len() < 3 {
        return false;
    }
    let last = parts[parts.len() - 1];
    if last.is_empty() || !last.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let head = &parts[..parts.len() - 1];
    // Any split of `head` into two non-empty groups joined by "--" must give valid words;
    // the Python regex accepts if some split works.
    (1..head.len()).any(|i| word(&head[..i].join("--")) && word(&head[i..].join("--")))
}

#[must_use]
pub fn load_state(path: &Path) -> State {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|value| {
            value.as_object().map(|map| {
                map.iter()
                    .map(|(k, v)| {
                        let names = v
                            .as_array()
                            .map(|a| {
                                a.iter()
                                    .map(|n| {
                                        n.as_str().map_or_else(|| n.to_string(), str::to_owned)
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        (k.clone(), names)
                    })
                    .collect()
            })
        })
        .unwrap_or_default()
}

pub fn save_state(path: &Path, state: &State) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    fs::write(
        &tmp,
        serde_json::to_vec(state).map_err(std::io::Error::other)?,
    )?;
    fs::rename(tmp, path)
}

#[must_use]
pub fn pick(folder: &Path, names: &[&str]) -> Option<String> {
    names
        .iter()
        .find(|name| fs::metadata(folder.join(name)).is_ok_and(|m| m.is_file() && m.len() > 0))
        .map(|name| (*name).to_owned())
}

fn seconds(time: SystemTime) -> f64 {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0., |d| d.as_secs_f64())
}

/// Segments with files still to send, oldest first.
#[must_use]
pub fn pending_files(
    root: &Path,
    state: &State,
    include_rlog: bool,
    now: f64,
) -> Vec<(String, Vec<String>)> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut dirs: Vec<(f64, String)> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let mtime = seconds(e.metadata().ok()?.modified().ok()?);
            is_segment(&name).then_some((mtime, name))
        })
        .collect();
    dirs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = Vec::new();
    for (dir_mtime, name) in dirs {
        let path = root.join(&name);
        let Ok(files) = fs::read_dir(&path) else {
            continue;
        };
        let mut mtime = dir_mtime;
        let mut locked = false;
        for file in files.filter_map(Result::ok) {
            let file_name = file.file_name();
            if file_name.to_string_lossy().ends_with(".lock") {
                locked = true;
            }
            if let Ok(modified) = file.metadata().and_then(|m| m.modified()) {
                mtime = mtime.max(seconds(modified));
            }
        }
        if locked || now - mtime < SEGMENT_IDLE_S || now - mtime > MAX_SEGMENT_AGE_S {
            continue;
        }
        let done = state.get(&name).cloned().unwrap_or_default();
        let mut wanted = vec![pick(&path, QLOG_NAMES)];
        if include_rlog {
            wanted.push(pick(&path, RLOG_NAMES));
        }
        let todo: Vec<String> = wanted
            .into_iter()
            .flatten()
            .filter(|n| !done.contains(n))
            .collect();
        if !todo.is_empty() {
            out.push((name, todo));
        }
    }
    out
}

pub fn prune(root: &Path, state: &mut State) {
    state.retain(|segment, _| root.join(segment).is_dir());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn segment_names() {
        assert!(is_segment("0000014c--d536b0cd87--2"));
        assert!(is_segment("2026-12-15--09-10-00--0"));
        assert!(!is_segment("0000014c--d536b0cd87"));
        assert!(!is_segment("0000014c--d536b0cd87--x"));
        assert!(!is_segment("boot"));
        assert!(!is_segment("a b--c--1"));
    }

    fn touch(path: &Path, age_s: u64) {
        fs::write(path, b"x").unwrap();
        let t = SystemTime::now() - Duration::from_secs(age_s);
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(t)
            .unwrap();
    }

    #[test]
    fn picks_idle_unlocked_segments_and_skips_sent() {
        let root = std::env::temp_dir().join(format!("sangok-upload-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for (seg, age) in [
            ("a--b--0", 300),
            ("a--b--1", 10),
            ("a--b--2", 300),
            ("a--b--3", 4 * 86400),
        ] {
            fs::create_dir_all(root.join(seg)).unwrap();
            touch(&root.join(seg).join("qlog.zst"), age);
            touch(&root.join(seg).join("rlog.zst"), age);
        }
        touch(&root.join("a--b--2").join("rlog.lock"), 300);
        for seg in ["a--b--0", "a--b--1", "a--b--2", "a--b--3"] {
            let t = SystemTime::now()
                - Duration::from_secs(if seg == "a--b--3" { 4 * 86400 } else { 300 });
            fs::File::open(root.join(seg)).unwrap().set_modified(t).ok();
        }
        let now = seconds(SystemTime::now());
        let mut state = State::new();
        let out = pending_files(&root, &state, false, now);
        assert_eq!(
            out,
            vec![("a--b--0".to_owned(), vec!["qlog.zst".to_owned()])]
        );
        let out = pending_files(&root, &state, true, now);
        assert_eq!(out[0].1, ["qlog.zst", "rlog.zst"]);
        state.insert("a--b--0".into(), vec!["qlog.zst".into()]);
        assert!(pending_files(&root, &state, false, now).is_empty());
        state.insert("gone--x--9".into(), vec![]);
        prune(&root, &mut state);
        assert!(!state.contains_key("gone--x--9"));
        let path = root.join("state.json");
        save_state(&path, &state).unwrap();
        assert_eq!(load_state(&path), state);
        fs::remove_dir_all(&root).unwrap();
    }
}
