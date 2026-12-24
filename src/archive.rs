// Copyright 2025 ecki
// SPDX-License-Identifier: Apache-2.0

//! Bundling files and directories into a tar archive and extracting it safely.

use std::fs::{self, File};
use std::io::{self, Cursor};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use tar::{Archive, Builder, EntryType};
use thiserror::Error;

#[derive(Error, Debug)]
pub enum ArchiveError {
    #[error("{}: {source}", path.display())]
    File { path: PathBuf, source: io::Error },
    #[error("Unsafe path in archive: {0}")]
    UnsafePath(String),
    #[error("Unsupported entry in archive: {0}")]
    Unsupported(String),
    #[error("Invalid tar archive: {0}")]
    Invalid(io::Error),
}

fn at(path: &Path) -> impl FnOnce(io::Error) -> ArchiveError + '_ {
    move |source| ArchiveError::File { path: path.to_owned(), source }
}

/// Bundles files and directories (recursively), each stored under its own base name.
pub fn build(paths: &[PathBuf]) -> Result<Vec<u8>, ArchiveError> {
    let mut tar = Builder::new(Vec::new());
    tar.follow_symlinks(false);
    tar.sparse(false);

    for path in paths {
        let name = match path.components().next_back() {
            Some(Component::Normal(name)) => PathBuf::from(name),
            // ".." has no usable name of its own, look up the real one.
            Some(Component::ParentDir) => {
                let real = path.canonicalize().map_err(at(path))?;
                real.file_name().map(PathBuf::from).unwrap_or_default()
            }
            // "." and "/": the contents end up at the top level of the archive.
            _ => PathBuf::new(),
        };
        append(&mut tar, path, &name)?;
    }
    tar.into_inner().map_err(ArchiveError::Invalid)
}

fn append(tar: &mut Builder<Vec<u8>>, path: &Path, name: &Path) -> Result<(), ArchiveError> {
    let file_type = fs::symlink_metadata(path).map_err(at(path))?.file_type();

    if file_type.is_dir() {
        if !name.as_os_str().is_empty() {
            tar.append_dir(name, path).map_err(at(path))?;
        }
        let mut children = fs::read_dir(path)
            .and_then(|entries| entries.map(|e| e.map(|e| e.file_name())).collect::<io::Result<Vec<_>>>())
            .map_err(at(path))?;
        children.sort();
        for child in children {
            append(tar, &path.join(&child), &name.join(&child))?;
        }
    } else if file_type.is_file() || file_type.is_symlink() {
        tar.append_path_with_name(path, name).map_err(at(path))?;
    } else {
        tracing::warn!("Skipping special file: {}", path.display());
    }
    Ok(())
}

/// Extracts the archive into `output_dir` and returns the extracted files.
///
/// Follows the rules of Python's `data` extraction filter: nothing may end up
/// or point outside of `output_dir`, and device files are refused.
pub fn extract(tar_bytes: &[u8], output_dir: &Path) -> Result<Vec<PathBuf>, ArchiveError> {
    // Validate everything first, so that a bad archive leaves nothing behind.
    for_each_entry(tar_bytes, |_, _| Ok(()))?;

    fs::create_dir_all(output_dir).map_err(at(output_dir))?;
    let root = output_dir.canonicalize().map_err(at(output_dir))?;
    let mut extracted = Vec::new();

    for_each_entry(tar_bytes, |entry, item| {
        let target = root.join(&item.path);
        match item.kind {
            Kind::Directory => {
                create_dirs(&root, &item.path)?;
                return Ok(());
            }
            Kind::File => {
                prepare_target(&root, &item.path)?;
                let mut file = File::create(&target).map_err(at(&target))?;
                io::copy(entry, &mut file).map_err(at(&target))?;
                set_metadata(&file, entry.header()).map_err(at(&target))?;
                extracted.push(output_dir.join(&item.path));
            }
            Kind::Symlink(link) => {
                prepare_target(&root, &item.path)?;
                symlink(&link, &target).map_err(at(&target))?;
            }
            Kind::HardLink(source) => {
                let source = root.join(source);
                // The source may itself be reached through a symlink.
                let real = source.canonicalize().map_err(at(&source))?;
                if !real.starts_with(&root) {
                    return Err(ArchiveError::UnsafePath(item.path.display().to_string()));
                }
                if real != target {
                    prepare_target(&root, &item.path)?;
                    fs::copy(&real, &target).map_err(at(&target))?;
                }
            }
        }
        Ok(())
    })?;
    Ok(extracted)
}

enum Kind {
    File,
    Directory,
    Symlink(PathBuf),
    HardLink(PathBuf),
}

struct Item {
    /// Normalized path relative to the output directory.
    path: PathBuf,
    kind: Kind,
}

fn for_each_entry(
    tar_bytes: &[u8],
    mut f: impl FnMut(&mut tar::Entry<Cursor<&[u8]>>, Item) -> Result<(), ArchiveError>,
) -> Result<(), ArchiveError> {
    let mut archive = Archive::new(Cursor::new(tar_bytes));
    for entry in archive.entries().map_err(ArchiveError::Invalid)? {
        let mut entry = entry.map_err(ArchiveError::Invalid)?;
        let raw_path = entry.path().map_err(ArchiveError::Invalid)?.into_owned();
        let display = raw_path.display().to_string();
        let unsafe_path = || ArchiveError::UnsafePath(display.clone());

        let path = normalize(Path::new(""), &raw_path, true).ok_or_else(unsafe_path)?;
        let link = entry
            .link_name()
            .map_err(ArchiveError::Invalid)?
            .map(|link| link.into_owned());

        let kind = match (entry.header().entry_type(), link) {
            (EntryType::XGlobalHeader, _) => continue,
            (EntryType::Directory, _) => Kind::Directory,
            (EntryType::Regular | EntryType::Continuous | EntryType::GNUSparse, _) => Kind::File,
            (EntryType::Symlink, Some(link)) => {
                let parent = path.parent().unwrap_or(Path::new(""));
                normalize(parent, &link, false).ok_or_else(unsafe_path)?;
                Kind::Symlink(link)
            }
            (EntryType::Link, Some(link)) => {
                Kind::HardLink(normalize(Path::new(""), &link, true).ok_or_else(unsafe_path)?)
            }
            _ => return Err(ArchiveError::Unsupported(display)),
        };
        if path.as_os_str().is_empty() && !matches!(kind, Kind::Directory) {
            return Err(unsafe_path());
        }
        f(&mut entry, Item { path, kind })?;
    }
    Ok(())
}

/// Resolves `path` against `base` lexically; `None` if that leaves the root.
fn normalize(base: &Path, path: &Path, strip_root: bool) -> Option<PathBuf> {
    let mut result = base.to_owned();
    for component in path.components() {
        match component {
            Component::Normal(part) => result.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                if !result.pop() {
                    return None;
                }
            }
            Component::RootDir if strip_root => {}
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(result)
}

/// Creates `relative` below `root` step by step, refusing symlinks that lead outside.
fn create_dirs(root: &Path, relative: &Path) -> Result<(), ArchiveError> {
    let mut current = root.to_owned();
    for part in relative.components() {
        current.push(part);
        match fs::create_dir(&current) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(at(&current)(e)),
            _ => {}
        }
        if !current.canonicalize().map_err(at(&current))?.starts_with(root) {
            return Err(ArchiveError::UnsafePath(relative.display().to_string()));
        }
    }
    Ok(())
}

/// Creates the parent directories and removes an existing file, so that writing
/// never goes through a symlink (or into another hard link) at that path.
fn prepare_target(root: &Path, relative: &Path) -> Result<(), ArchiveError> {
    create_dirs(root, relative.parent().unwrap_or(Path::new("")))?;
    let target = root.join(relative);
    match fs::symlink_metadata(&target) {
        Ok(metadata) if !metadata.is_dir() => fs::remove_file(&target).map_err(at(&target)),
        _ => Ok(()),
    }
}

fn set_metadata(file: &File, header: &tar::Header) -> io::Result<()> {
    if let Some(mtime) = header.mtime().ok().and_then(|t| UNIX_EPOCH.checked_add(Duration::from_secs(t))) {
        file.set_modified(mtime)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Same as Python: owner may always read/write, group/others never write,
        // and nobody may execute what the owner could not.
        let mut mode = (header.mode()? & 0o755) | 0o600;
        if mode & 0o100 == 0 {
            mode &= !0o111;
        }
        file.set_permissions(fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

#[cfg(unix)]
fn symlink(link: &Path, target: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(link, target)
}

#[cfg(windows)]
fn symlink(link: &Path, target: &Path) -> io::Result<()> {
    if target.parent().is_some_and(|parent| parent.join(link).is_dir()) {
        std::os::windows::fs::symlink_dir(link, target)
    } else {
        std::os::windows::fs::symlink_file(link, target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw_tar(entries: &[(&str, EntryType, &str)]) -> Vec<u8> {
        let mut tar = Builder::new(Vec::new());
        for (name, entry_type, content) in entries {
            let mut header = tar::Header::new_gnu();
            // Written directly: the safe setters refuse "..".
            header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            header.set_entry_type(*entry_type);
            header.set_mode(0o644);
            let data = if entry_type.is_file() {
                *content
            } else {
                header.as_old_mut().linkname[..content.len()].copy_from_slice(content.as_bytes());
                ""
            };
            header.set_size(data.len() as u64);
            header.set_cksum();
            tar.append(&header, data.as_bytes()).unwrap();
        }
        tar.into_inner().unwrap()
    }

    #[test]
    fn folder_roundtrip_preserves_structure() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("mein ordner ü");
        let long = "x".repeat(150);
        fs::create_dir_all(folder.join("sub/empty")).unwrap();
        fs::write(folder.join("root.txt"), "root").unwrap();
        fs::write(folder.join("sub").join(&long), "nested").unwrap();

        let out = dir.path().join("out");
        let files = extract(&build(&[folder]).unwrap(), &out).unwrap();
        let base = out.join("mein ordner ü");
        assert_eq!(files, [base.join("root.txt"), base.join("sub").join(&long)]);
        assert_eq!(fs::read_to_string(&files[1]).unwrap(), "nested");
        assert!(base.join("sub/empty").is_dir());
    }

    #[test]
    fn unsafe_entries_are_rejected_without_writing_anything() {
        use EntryType::*;
        for bad in [
            ("../evil.txt", Regular, "pwned"),
            ("a/../../evil.txt", Regular, "pwned"),
            ("link", Symlink, "/etc/passwd"),
            ("link", Symlink, "../outside"),
            ("link", Link, "../outside"),
            ("fifo", Fifo, ""),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let out = dir.path().join("out");
            let tar = raw_tar(&[("ok.txt", Regular, "ok"), bad]);
            assert!(extract(&tar, &out).is_err(), "{bad:?}");
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0, "{bad:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn existing_symlinks_do_not_lead_outside() {
        let dir = tempfile::tempdir().unwrap();
        let (out, outside) = (dir.path().join("out"), dir.path().join("outside"));
        fs::create_dir_all(&out).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("file"), "original").unwrap();
        symlink(&outside, &out.join("dir")).unwrap();
        symlink(&outside.join("file"), &out.join("file")).unwrap();

        assert!(extract(&raw_tar(&[("dir/file", EntryType::Regular, "x")]), &out).is_err());
        extract(&raw_tar(&[("file", EntryType::Regular, "x")]), &out).unwrap();
        assert_eq!(fs::read_to_string(outside.join("file")).unwrap(), "original");
        assert_eq!(fs::read_to_string(out.join("file")).unwrap(), "x");
    }

    #[test]
    fn hard_links_and_absolute_names() {
        let dir = tempfile::tempdir().unwrap();
        let tar = raw_tar(&[
            ("/abs/a", EntryType::Regular, "data"),
            ("abs/b", EntryType::Link, "abs/a"),
        ]);
        extract(&tar, dir.path()).unwrap();
        assert_eq!(fs::read_to_string(dir.path().join("abs/b")).unwrap(), "data");
    }
}
