//! Finding and opening the collection.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use amgi_core::{CARDS_DIR, CardCollection, DB_FILE, REVIEWS_DIR};

use crate::text;

/// The app's preferences: the bundle's, then a `swift run` build's, which is named after its executable.
const APP_DOMAINS: [&str; 2] = ["io.github.alisheryeginbay.amgi", "Amgi"];

pub fn open(dir: Option<&Path>) -> Result<Arc<CardCollection>, String> {
    let root = match dir {
        Some(dir) => dir.to_path_buf(),
        None => find_upwards().or_else(app_folder).ok_or(
            "no collection found here or in the app; pass --dir or set AMGI_DIR".to_string(),
        )?,
    };
    if !root.is_dir() {
        return Err(format!("{} is not a folder", root.display()));
    }
    let collection = CardCollection::open(root.to_string_lossy().into_owned()).map_err(|e| e.to_string())?;
    collection.set_utc_offset(text::utc_offset(text::now()));
    Ok(collection)
}

/// The nearest folder at or above the current one that amgi has opened, as git finds
/// `.git`: one with `reviews` beside `cards`, or a review database from before the logs.
fn find_upwards() -> Option<PathBuf> {
    let cwd = std::env::current_dir().ok()?;
    let opened = |dir: &&Path| {
        (dir.join(REVIEWS_DIR).is_dir() && dir.join(CARDS_DIR).is_dir()) || dir.join(DB_FILE).is_file()
    };
    cwd.ancestors().find(opened).map(Path::to_path_buf)
}

/// The folder last opened in the app.
fn app_folder() -> Option<PathBuf> {
    APP_DOMAINS.iter().find_map(|domain| {
        let out = Command::new("defaults").args(["read", domain, "collectionPath"]).output().ok()?;
        let path = String::from_utf8(out.stdout).ok()?;
        let path = PathBuf::from(path.trim_end_matches('\n'));
        (out.status.success() && path.is_dir()).then_some(path)
    })
}
