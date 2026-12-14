//! Admission for Dev Junk › Projects: which folders inside a chosen folder are
//! regenerable build output of the project they sit in. Rules mirror Purge's
//! `ProjectArtifactCatalog` (MIT, © 2026 Jithin Sabu, commit 7ef6695), which the
//! Swift scanner uses to find them; a test keeps both tables identical.
use super::filesystem_inventory::{open_descriptor_child, DescriptorDirectory};
use super::selected_dev_junk::open_relative;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

/// `(folder relative to the project root, marker files, marker extensions, refuse when inside)`.
type Rule = (
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
    &'static [&'static str],
);

const PACKAGE: &[&str] = &["package.json"];
const NUXT: &[&str] = &[
    "nuxt.config.ts",
    "nuxt.config.js",
    "nuxt.config.mjs",
    "nuxt.config.cjs",
];
const PYTHON: &[&str] = &["requirements.txt", "pyproject.toml"];
const GRADLE: &[&str] = &["build.gradle", "build.gradle.kts"];
const DOTNET: &[&str] = &["csproj", "fsproj", "vbproj", "sln"];
const UNITY: &[&str] = &["ProjectSettings/ProjectVersion.txt"];
const NONE: &[&str] = &[];

pub(crate) const RULES: &[Rule] = &[
    ("node_modules", PACKAGE, NONE, NONE),
    (".next", PACKAGE, NONE, NONE),
    (".nuxt", NUXT, NONE, NONE),
    (".output", NUXT, NONE, NONE),
    (".svelte-kit", PACKAGE, NONE, NONE),
    (".astro", PACKAGE, NONE, NONE),
    (".angular", PACKAGE, NONE, NONE),
    (".turbo", PACKAGE, NONE, NONE),
    (".parcel-cache", PACKAGE, NONE, NONE),
    ("node_modules/.vite", PACKAGE, NONE, NONE),
    ("target", &["Cargo.toml"], NONE, NONE),
    ("venv", PYTHON, NONE, NONE),
    (".venv", PYTHON, NONE, NONE),
    (".pytest_cache", PYTHON, NONE, NONE),
    (".mypy_cache", PYTHON, NONE, NONE),
    (".ruff_cache", PYTHON, NONE, NONE),
    (".tox", &["tox.ini"], NONE, NONE),
    (".dart_tool", &["pubspec.yaml"], NONE, NONE),
    ("build", &["pubspec.yaml"], NONE, NONE),
    (
        ".gradle",
        &[
            "build.gradle",
            "build.gradle.kts",
            "settings.gradle",
            "settings.gradle.kts",
            "android/build.gradle",
            "android/build.gradle.kts",
        ],
        NONE,
        NONE,
    ),
    ("Pods", &["Podfile"], NONE, NONE),
    ("ios/Pods", &["ios/Podfile"], NONE, NONE),
    (".build", &["Package.swift"], NONE, NONE),
    ("_build", &["mix.exs"], NONE, NONE),
    ("deps", &["mix.exs"], NONE, NONE),
    ("target", &["pom.xml"], NONE, NONE),
    ("build", GRADLE, NONE, NONE),
    ("target", &["build.sbt"], NONE, NONE),
    ("project/target", &["build.sbt"], NONE, NONE),
    ("bin", NONE, DOTNET, NONE),
    ("obj", NONE, DOTNET, NONE),
    ("vendor", &["composer.json"], NONE, NONE),
    ("vendor/bundle", &["Gemfile"], NONE, NONE),
    (".stack-work", &["stack.yaml"], NONE, NONE),
    ("dist-newstyle", NONE, &["cabal"], NONE),
    (".zig-cache", &["build.zig"], NONE, NONE),
    ("zig-cache", &["build.zig"], NONE, NONE),
    ("zig-out", &["build.zig"], NONE, NONE),
    ("_build", &["dune-project"], NONE, NONE),
    ("build", &["CMakeLists.txt"], NONE, NONE),
    (
        ".terraform",
        NONE,
        &["tf"],
        &[
            "terraform.tfstate",
            "terraform.tfstate.backup",
            "environment",
        ],
    ),
    (".godot", &["project.godot"], NONE, NONE),
    ("Library", UNITY, NONE, NONE),
    ("Temp", UNITY, NONE, NONE),
    ("Intermediate", NONE, &["uproject"], NONE),
    ("DerivedDataCache", NONE, &["uproject"], NONE),
];

/// The central deletion-tree limit: a larger folder could not be verified at execution.
const MAX_TREE_ENTRIES: u64 = crate::cleaner::MAX_DELETION_TREE_ENTRIES;
/// How often a walk reports how many entries it has read.
const PROGRESS_EVERY: u64 = 4_096;
const MAX_TREE_DEPTH: usize = 128;
const GIT_LOCKS: [&str; 2] = ["index.lock", "HEAD.lock"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    NotAllowed,
    Protected,
    InUse,
    Changed,
    TooLarge,
    Unverifiable,
}

/// A request is only a relative path of plain names; the chosen folder itself and anything
/// inside a cleanup stage never qualify.
pub(crate) fn parse_request(request: &str) -> Option<PathBuf> {
    let path = Path::new(request);
    let plain = path
        .components()
        .all(|c| matches!(c, Component::Normal(name) if !crate::cleaner::is_stage_name(name)));
    (plain && path.components().next().is_some()).then(|| path.to_path_buf())
}

/// The project-anchored checks, repeated immediately before each move: the folder is a real
/// directory matching a catalogued rule of the project it sits in, holds no refused file,
/// and no git lock is held on the project. Returns the opened folder.
pub(crate) fn check_anchor(
    root: &File,
    root_path: &Path,
    relative: &Path,
) -> Result<File, Refusal> {
    let artifact = match open_relative(root, relative) {
        Ok(Some(file)) if file.metadata().is_ok_and(|m| m.is_dir()) => file,
        Ok(_) => return Err(Refusal::Changed),
        Err(error) if error.kind() == ErrorKind::NotFound => return Err(Refusal::Changed),
        Err(_) => return Err(Refusal::Unverifiable),
    };
    let parts: Vec<&OsStr> = relative.iter().collect();
    let mut matched = None;
    for (folder, markers, extensions, refuse) in RULES {
        let depth = folder.split('/').count();
        if depth > parts.len()
            || !folder
                .split('/')
                .zip(&parts[parts.len() - depth..])
                .all(|(want, have)| OsStr::new(want) == *have)
        {
            continue;
        }
        let project: PathBuf = parts[..parts.len() - depth].iter().collect();
        let Ok(Some(project_dir)) = open_relative(root, &project) else {
            continue;
        };
        if !matches_root(&project_dir, markers, extensions) {
            continue;
        }
        if refuse
            .iter()
            .any(|name| exists(&artifact, OsStr::new(name)) != Some(false))
        {
            return Err(Refusal::Protected);
        }
        matched = Some(project);
        break;
    }
    let project = matched.ok_or(Refusal::NotAllowed)?;
    match git_locked(root, root_path, &project) {
        Some(false) => Ok(artifact),
        Some(true) => Err(Refusal::InUse),
        None => Err(Refusal::Unverifiable),
    }
}

/// What a folder held when it was inspected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Tree {
    /// Entries below the folder.
    pub entries: u64,
    /// Logical size of its regular files.
    pub bytes: u64,
    /// Order-independent digest of every entry's identity, size and modification time.
    /// Compared before the move, so a change inside is refused before anything is staged.
    pub fingerprint: u64,
    /// The latest modification time (Unix seconds) of the folder or anything inside it.
    pub newest: i64,
}

/// Walks the opened folder without following links. Refuses repositories, secrets and
/// Terraform state anywhere inside, and trees the central mutation path cannot verify.
/// Memory stays constant: entries are counted and folded into the fingerprint, never kept.
pub(crate) fn inspect_tree(
    folder: &File,
    max_entries: u64,
    cancelled: &mut impl FnMut() -> bool,
    progress: &mut impl FnMut(u64),
) -> Result<Tree, Refusal> {
    inspect_tree_refusing(folder, max_entries, &|_| false, cancelled, progress)
}

/// As `inspect_tree`, also refusing a tree that holds an entry named as `refused` says.
pub(crate) fn inspect_tree_refusing(
    folder: &File,
    max_entries: u64,
    refused: &dyn Fn(&OsStr) -> bool,
    cancelled: &mut impl FnMut() -> bool,
    progress: &mut impl FnMut(u64),
) -> Result<Tree, Refusal> {
    let metadata = folder.metadata().map_err(|_| Refusal::Unverifiable)?;
    let mut remaining = max_entries;
    let mut tree = Tree {
        entries: 0,
        bytes: 0,
        fingerprint: entry_digest(0, OsStr::new(""), &metadata),
        newest: metadata.mtime(),
    };
    let mut walker = Walker {
        remaining: &mut remaining,
        tree: &mut tree,
        refused,
        cancelled,
        progress,
    };
    walker.walk(folder, metadata.ino(), 0)?;
    Ok(tree)
}

pub(crate) fn inspect(
    folder: &File,
    cancelled: &mut impl FnMut() -> bool,
    progress: &mut impl FnMut(u64),
) -> Result<Tree, Refusal> {
    inspect_tree(folder, MAX_TREE_ENTRIES, cancelled, progress)
}

/// As `inspect`, also refusing a folder that holds an entry `refused` names.
pub(crate) fn inspect_refusing(
    folder: &File,
    refused: &dyn Fn(&OsStr) -> bool,
    cancelled: &mut impl FnMut() -> bool,
    progress: &mut impl FnMut(u64),
) -> Result<Tree, Refusal> {
    inspect_tree_refusing(folder, MAX_TREE_ENTRIES, refused, cancelled, progress)
}

fn entry_digest(parent: u64, name: &OsStr, metadata: &std::fs::Metadata) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (
        parent,
        name.as_bytes(),
        metadata.dev(),
        metadata.ino(),
        metadata.mode(),
    )
        .hash(&mut hasher);
    (metadata.size(), metadata.mtime(), metadata.mtime_nsec()).hash(&mut hasher);
    hasher.finish()
}

struct Walker<'a, C, P> {
    remaining: &'a mut u64,
    tree: &'a mut Tree,
    refused: &'a dyn Fn(&OsStr) -> bool,
    cancelled: &'a mut C,
    progress: &'a mut P,
}

impl<C: FnMut() -> bool, P: FnMut(u64)> Walker<'_, C, P> {
    fn walk(&mut self, dir: &File, inode: u64, depth: usize) -> Result<(), Refusal> {
        if depth >= MAX_TREE_DEPTH {
            return Err(Refusal::TooLarge);
        }
        let mut entries = DescriptorDirectory::new(dir).map_err(|_| Refusal::Unverifiable)?;
        while let Some(name) = entries.next_name().map_err(|_| Refusal::Unverifiable)? {
            if (self.cancelled)() {
                return Err(Refusal::Unverifiable);
            }
            *self.remaining = self.remaining.checked_sub(1).ok_or(Refusal::TooLarge)?;
            self.tree.entries += 1;
            if self.tree.entries.is_multiple_of(PROGRESS_EVERY) {
                (self.progress)(self.tree.entries);
            }
            if is_protected_name(&name) || (self.refused)(&name) {
                return Err(Refusal::Protected);
            }
            // Links and special files are moved as entries, never followed; their folder's
            // modification time stands for them in the fingerprint.
            let Some(child) =
                open_descriptor_child(dir, &name).map_err(|_| Refusal::Unverifiable)?
            else {
                continue;
            };
            let metadata = child.metadata().map_err(|_| Refusal::Unverifiable)?;
            self.tree.fingerprint = self
                .tree
                .fingerprint
                .wrapping_add(entry_digest(inode, &name, &metadata));
            self.tree.newest = self.tree.newest.max(metadata.mtime());
            if metadata.is_dir() {
                self.walk(&child, metadata.ino(), depth + 1)?;
            } else {
                self.tree.bytes = self.tree.bytes.saturating_add(metadata.len());
            }
        }
        Ok(())
    }
}

fn is_protected_name(name: &OsStr) -> bool {
    let name = name.as_bytes();
    name == b".git"
        || name == b".env"
        || name.starts_with(b".env.")
        || name.ends_with(b".tfstate")
        || name.ends_with(b".tfstate.backup")
}

/// `Some(true)` present (including as a link), `Some(false)` absent, `None` unreadable.
fn exists(dir: &File, relative: &OsStr) -> Option<bool> {
    let mut handle = dir.try_clone().ok()?;
    for name in Path::new(relative).iter() {
        match open_descriptor_child(&handle, name) {
            Ok(Some(next)) => handle = next,
            Ok(None) => return Some(true),
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) =>
            {
                return Some(false)
            }
            Err(_) => return None,
        }
    }
    Some(true)
}

fn matches_root(project: &File, markers: &[&str], extensions: &[&str]) -> bool {
    if markers
        .iter()
        .any(|marker| exists(project, OsStr::new(marker)) == Some(true))
    {
        return true;
    }
    if extensions.is_empty() {
        return false;
    }
    let Ok(mut entries) = DescriptorDirectory::new(project) else {
        return false;
    };
    while let Ok(Some(name)) = entries.next_name() {
        let path = Path::new(&name);
        if name.as_bytes().starts_with(b".") {
            continue;
        }
        if let Some(extension) = path.extension().and_then(OsStr::to_str) {
            if extensions
                .iter()
                .any(|want| want.eq_ignore_ascii_case(extension))
            {
                return true;
            }
        }
    }
    false
}

/// Whether git holds a lock on the repository containing `project`, looking no higher than
/// the chosen folder. `None` when the repository's state cannot be read inside the scope.
fn git_locked(root: &File, root_path: &Path, project: &Path) -> Option<bool> {
    let mut candidate = project.to_path_buf();
    loop {
        let dot_git = candidate.join(".git");
        match open_relative(root, &dot_git) {
            Ok(Some(handle)) => {
                let git_dir = if handle.metadata().ok()?.is_dir() {
                    handle
                } else {
                    linked_git_dir(root, root_path, &candidate, handle)?
                };
                let mut locked = false;
                for lock in GIT_LOCKS {
                    locked |= exists(&git_dir, OsStr::new(lock))?;
                }
                return Some(locked);
            }
            // A linked `.git` cannot be trusted.
            Ok(None) => return None,
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return None,
        }
        if !candidate.pop() {
            return Some(false);
        }
    }
}

/// A worktree's `.git` file names its git dir; only one inside the chosen folder can be read.
fn linked_git_dir(
    root: &File,
    root_path: &Path,
    repository: &Path,
    mut file: File,
) -> Option<File> {
    let mut text = Vec::new();
    file.by_ref().take(4096).read_to_end(&mut text).ok()?;
    let text = String::from_utf8(text).ok()?;
    let line = text.lines().find(|line| {
        line.trim_start()
            .to_ascii_lowercase()
            .starts_with("gitdir:")
    })?;
    let target = Path::new(line.trim_start()["gitdir:".len()..].trim());
    let absolute = if target.is_absolute() {
        target.to_path_buf()
    } else {
        root_path.join(repository).join(target)
    };
    let mut relative = PathBuf::new();
    for component in absolute.strip_prefix(root_path).ok()?.components() {
        match component {
            Component::Normal(name) => relative.push(name),
            Component::ParentDir if relative.pop() => {}
            Component::CurDir => {}
            _ => return None,
        }
    }
    let dir = open_relative(root, &relative).ok()??;
    dir.metadata().ok()?.is_dir().then_some(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_match_the_swift_catalog() {
        let swift =
            include_str!("../../emerald-gui/EmeraldCore/Features/Cleanup/DevProjectScanner.swift");
        let start = swift.find("static let rules").unwrap();
        let body = &swift[start..start + swift[start..].find("\n    ]").unwrap()];
        let field = |text: &str, key: &str| -> Vec<String> {
            let Some(at) = text.find(&format!("{key}: [")) else {
                return Vec::new();
            };
            let list = &text[at + key.len() + 3..];
            list[..list.find(']').unwrap()]
                .split(',')
                .map(|item| item.trim().trim_matches('"').to_string())
                .filter(|item| !item.is_empty())
                .collect()
        };
        let swift_rules: Vec<_> = body
            .split(".init(kind:")
            .skip(1)
            .map(|rule| {
                let folder = &rule[rule.find("folder: \"").unwrap() + 9..];
                (
                    folder[..folder.find('"').unwrap()].to_string(),
                    field(rule, "rootMarkers"),
                    field(rule, "rootMarkerExtensions"),
                    field(rule, "refuseWhenPresent"),
                )
            })
            .collect();
        let rust_rules: Vec<_> = RULES
            .iter()
            .map(|(folder, markers, extensions, refuse)| {
                let owned = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
                (
                    folder.to_string(),
                    owned(markers),
                    owned(extensions),
                    owned(refuse),
                )
            })
            .collect();
        assert_eq!(swift_rules.len(), 46);
        assert_eq!(rust_rules, swift_rules);
    }

    #[test]
    fn a_tree_over_the_entry_limit_is_too_large() {
        let temp = tempfile::tempdir().unwrap();
        for index in 0..5 {
            std::fs::write(temp.path().join(index.to_string()), b"x").unwrap();
        }
        let open = || File::open(temp.path()).unwrap();
        assert_eq!(
            inspect_tree(&open(), 3, &mut || false, &mut |_| {}),
            Err(Refusal::TooLarge)
        );
        assert_eq!(
            inspect_tree(&open(), 5, &mut || false, &mut |_| {}).map(|t| (t.entries, t.bytes)),
            Ok((5, 5))
        );
    }

    #[test]
    fn requests_must_be_plain_relative_names() {
        assert!(parse_request("web/node_modules").is_some());
        for request in ["", "/web/node_modules", "../web", "web/../x", "./web"] {
            assert!(parse_request(request).is_none(), "{request}");
        }
    }
}
