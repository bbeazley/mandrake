use std::fs;
use std::path::{Path, PathBuf};

use crate::VirtualFileSystem;

#[derive(Clone, Copy)]
enum EntryFilter {
    Any,
    Dir,
    File,
}

impl EntryFilter {
    fn matches_native(self, path: &Path) -> bool {
        match self {
            Self::Any => path.exists(),
            Self::Dir => path.is_dir(),
            Self::File => path.is_file(),
        }
    }

    fn matches_vfs(self, vfs: &dyn VirtualFileSystem, entry: &str) -> bool {
        match self {
            Self::Any => vfs.exists(entry),
            Self::Dir => vfs.exists(entry) && !vfs.is_file(entry),
            Self::File => vfs.is_file(entry),
        }
    }
}

fn find_ci_native(parent: &Path, name: &str, filter: EntryFilter) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    // Scan read_dir before checking parent.join(name) so case-insensitive
    // filesystems preserve the existing on-disk entry casing.
    match fs::read_dir(parent) {
        Ok(entries) => {
            let mut matches = Vec::new();
            for entry in entries.flatten() {
                let entry_name = entry.file_name();
                let Some(entry_str) = entry_name.to_str() else {
                    continue;
                };
                if !entry_str.eq_ignore_ascii_case(name) {
                    continue;
                }
                let path = entry.path();
                if !filter.matches_native(&path) {
                    continue;
                }
                if entry_str == name {
                    return Some(path);
                }
                matches.push(path);
            }
            matches.sort();
            matches.into_iter().next()
        }
        Err(_) => {
            let direct = parent.join(name);
            filter.matches_native(&direct).then_some(direct)
        }
    }
}

pub fn find_ci_child(parent: &Path, name: &str) -> Option<PathBuf> {
    find_ci_native(parent, name, EntryFilter::Any)
}

pub fn find_ci_child_dir(parent: &Path, name: &str) -> Option<PathBuf> {
    find_ci_native(parent, name, EntryFilter::Dir)
}

pub fn find_ci_child_file(parent: &Path, name: &str) -> Option<PathBuf> {
    find_ci_native(parent, name, EntryFilter::File)
}

pub fn resolve_ci_dir_or_join(parent: &Path, name: &str) -> PathBuf {
    find_ci_child_dir(parent, name).unwrap_or_else(|| parent.join(name))
}

fn find_ci_in_vfs(
    vfs: &dyn VirtualFileSystem,
    parent: &Path,
    name: &str,
    filter: EntryFilter,
) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    let parent_s = parent.to_string_lossy();
    let mut entries = vfs.list_dir(&parent_s);
    if entries.is_empty() && parent_s.contains('\\') {
        entries = vfs.list_dir(&parent_s.replace('\\', "/"));
    }
    let mut matches = Vec::new();
    for entry in entries {
        let path = PathBuf::from(&entry);
        let Some(entry_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !entry_name.eq_ignore_ascii_case(name) || !filter.matches_vfs(vfs, &entry) {
            continue;
        }
        if entry_name == name {
            return Some(path);
        }
        matches.push(path);
    }
    matches.sort();
    if let Some(found) = matches.into_iter().next() {
        return Some(found);
    }
    let direct = parent.join(name);
    let direct_s = direct.to_string_lossy();
    if filter.matches_vfs(vfs, &direct_s) {
        return Some(direct);
    }
    if direct_s.contains('\\') {
        let slash_s = direct_s.replace('\\', "/");
        if filter.matches_vfs(vfs, &slash_s) {
            return Some(PathBuf::from(slash_s));
        }
    }
    None
}

pub fn vfs_find_ci_child(
    vfs: &dyn VirtualFileSystem,
    parent: &Path,
    name: &str,
) -> Option<PathBuf> {
    find_ci_in_vfs(vfs, parent, name, EntryFilter::Any)
}

pub fn vfs_find_ci_child_dir(
    vfs: &dyn VirtualFileSystem,
    parent: &Path,
    name: &str,
) -> Option<PathBuf> {
    find_ci_in_vfs(vfs, parent, name, EntryFilter::Dir)
}

pub fn vfs_find_ci_child_file(
    vfs: &dyn VirtualFileSystem,
    parent: &Path,
    name: &str,
) -> Option<PathBuf> {
    find_ci_in_vfs(vfs, parent, name, EntryFilter::File)
}

pub fn vfs_resolve_ci_dir_or_join(
    vfs: &dyn VirtualFileSystem,
    parent: &Path,
    name: &str,
) -> PathBuf {
    vfs_find_ci_child_dir(vfs, parent, name).unwrap_or_else(|| parent.join(name))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::{M2Error, MemoryVfs, SeekableRead};

    fn unique_temp_dir(label: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "mandrake-common-fs-ci-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn native_ci_resolvers_preserve_casing_prefer_exact_and_filter_kind() {
        let root = unique_temp_dir("native");
        let missing = root.join("missing");
        assert_eq!(find_ci_child(&missing, "tags"), None);
        assert_eq!(
            resolve_ci_dir_or_join(&missing, "tags"),
            missing.join("tags")
        );

        let empty = root.join("empty");
        fs::create_dir_all(&empty).unwrap();
        assert_eq!(find_ci_child_dir(&empty, "tags"), None);
        assert_eq!(resolve_ci_dir_or_join(&empty, "tags"), empty.join("tags"));

        let mixed = root.join("mixed");
        let mixed_tags = mixed.join("Tags");
        fs::create_dir_all(&mixed_tags).unwrap();
        let mixed_gor = mixed_tags.join("Private.gor");
        fs::write(&mixed_gor, b"gor").unwrap();
        assert_eq!(find_ci_child(&mixed, "tags"), Some(mixed_tags.clone()));
        assert_eq!(find_ci_child_dir(&mixed, "tags"), Some(mixed_tags.clone()));
        assert_eq!(find_ci_child_file(&mixed, "tags"), None);
        assert_eq!(resolve_ci_dir_or_join(&mixed, "tags"), mixed_tags);
        assert_eq!(
            find_ci_child_file(&mixed.join("Tags"), "PRIVATE.GOR"),
            Some(mixed_gor.clone())
        );
        assert_eq!(find_ci_child_dir(&mixed.join("Tags"), "PRIVATE.GOR"), None);
        assert_eq!(
            find_ci_child(&mixed.join("Tags"), "private.gor"),
            Some(mixed_gor)
        );

        let exact_root = root.join("exact");
        let upper = exact_root.join("Tags");
        let lower = exact_root.join("tags");
        fs::create_dir_all(&upper).unwrap();
        if fs::create_dir(&lower).is_ok() {
            assert_eq!(find_ci_child_dir(&exact_root, "tags"), Some(lower.clone()));
            assert_eq!(resolve_ci_dir_or_join(&exact_root, "tags"), lower);
        }

        let _ = fs::remove_dir_all(&root);
    }

    struct NonListingVfs {
        dirs: Vec<String>,
        files: Vec<String>,
    }

    impl VirtualFileSystem for NonListingVfs {
        fn read_file(&self, path: &str) -> Result<Vec<u8>, M2Error> {
            Err(M2Error::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                path,
            )))
        }

        fn open_reader(&self, path: &str) -> Result<Box<dyn SeekableRead + Send>, M2Error> {
            Err(M2Error::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                path,
            )))
        }

        fn exists(&self, path: &str) -> bool {
            self.dirs.iter().any(|d| d == path) || self.files.iter().any(|f| f == path)
        }

        fn is_file(&self, path: &str) -> bool {
            self.files.iter().any(|f| f == path)
        }

        fn list_dir(&self, _dir: &str) -> Vec<String> {
            Vec::new()
        }
    }

    struct ListingSlashVfs;

    impl VirtualFileSystem for ListingSlashVfs {
        fn read_file(&self, path: &str) -> Result<Vec<u8>, M2Error> {
            Err(M2Error::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                path,
            )))
        }

        fn open_reader(&self, path: &str) -> Result<Box<dyn SeekableRead + Send>, M2Error> {
            Err(M2Error::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                path,
            )))
        }

        fn exists(&self, path: &str) -> bool {
            matches!(path, "game/Tags" | "game/Tags/Small Install")
        }

        fn is_file(&self, path: &str) -> bool {
            path == "game/Tags/Small Install"
        }

        fn list_dir(&self, dir: &str) -> Vec<String> {
            if dir == "game/Tags" {
                vec!["game/Tags/Small Install".into()]
            } else {
                Vec::new()
            }
        }
    }

    #[test]
    fn vfs_ci_resolvers_handle_memory_vfs_and_non_listing_fallback() {
        let vfs = MemoryVfs::new();
        vfs.insert("game/Tags/Small Install", vec![1]);
        vfs.insert("game/Plugins/patch 1.8 interface", vec![2]);
        vfs.insert("both/Tags/a", vec![3]);
        vfs.insert("both/tags/b", vec![4]);

        let tags = vfs_find_ci_child_dir(&vfs, Path::new("game"), "tags").unwrap();
        assert_eq!(tags, Path::new("game/Tags"));
        assert_eq!(
            vfs_resolve_ci_dir_or_join(&vfs, Path::new("game"), "plugins"),
            Path::new("game/Plugins")
        );
        assert_eq!(
            vfs_find_ci_child_file(&vfs, &tags, "small install"),
            Some(Path::new("game/Tags/Small Install").to_path_buf())
        );
        assert_eq!(
            vfs_find_ci_child(&vfs, &tags, "SMALL INSTALL"),
            Some(Path::new("game/Tags/Small Install").to_path_buf())
        );
        assert_eq!(
            vfs_find_ci_child_dir(&vfs, Path::new("both"), "tags"),
            Some(Path::new("both/tags").to_path_buf())
        );
        assert_eq!(
            vfs_resolve_ci_dir_or_join(&vfs, Path::new("game"), "enhancements"),
            Path::new("game/enhancements")
        );

        assert_eq!(
            vfs_find_ci_child_file(&ListingSlashVfs, Path::new("game\\Tags"), "small install"),
            Some(PathBuf::from("game/Tags/Small Install"))
        );

        let no_list = NonListingVfs {
            dirs: vec!["tfl/tags".into(), "tfl/tags/plugins".into()],
            files: vec!["tfl/tags/PRIVATE.GOR".into()],
        };
        assert_eq!(
            vfs_find_ci_child_dir(&no_list, Path::new("tfl"), "tags"),
            Some(PathBuf::from("tfl/tags"))
        );
        assert_eq!(
            vfs_find_ci_child_file(&no_list, Path::new("tfl/tags"), "PRIVATE.GOR"),
            Some(PathBuf::from("tfl/tags/PRIVATE.GOR"))
        );
        assert_eq!(
            vfs_find_ci_child_file(&no_list, Path::new("tfl\\tags"), "PRIVATE.GOR"),
            Some(PathBuf::from("tfl/tags/PRIVATE.GOR"))
        );
        assert_eq!(
            vfs_find_ci_child_dir(&no_list, Path::new("tfl\\tags"), "plugins"),
            Some(PathBuf::from("tfl/tags/plugins"))
        );
        assert_eq!(
            vfs_find_ci_child_file(&no_list, Path::new("tfl\\tags"), "missing.gor"),
            None
        );
    }
}
