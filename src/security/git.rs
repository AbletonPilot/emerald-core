//! Which files Git tracks, read from `.git/index` with gitoxide's pure-Rust
//! parser. No `git` process runs and no object or history is read, so a result
//! means "in the index now" (committed or staged), not "ever committed".

use std::collections::HashSet;
use std::path::Path;

pub(crate) struct Index {
    tracked: HashSet<Vec<u8>>,
}

impl Index {
    /// `None` for a missing, SHA-256, split or otherwise unreadable index.
    pub(crate) fn load(git_dir: &Path) -> Option<Self> {
        if !git_dir.join("index").exists() && git_dir.join("HEAD").is_file() {
            // A new repository with nothing added yet tracks no file.
            return Some(Self {
                tracked: HashSet::new(),
            });
        }
        let file = gix_index::File::at(
            git_dir.join("index"),
            gix_index::hash::Kind::Sha1,
            false,
            Default::default(),
        )
        .ok()?;
        let tracked = file
            .entries()
            .iter()
            .map(|entry| entry.path(&file).to_vec())
            .collect();
        Some(Self { tracked })
    }

    /// `path` is relative to the repository root with `/` separators.
    pub(crate) fn tracks(&self, path: &str) -> bool {
        self.tracked.contains(path.as_bytes())
    }
}
