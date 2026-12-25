// Copyright 2025 ecki
// SPDX-License-Identifier: Apache-2.0

//! Bundling files and directories into a tar archive and extracting it safely.
//!
//! The rules are those of the Python tool: what one refuses to read, the other must not generate.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Cursor, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use tar::{Archive, Builder, EntryType};
use thiserror::Error;

pub const MAX_ARCHIVE_SIZE: usize = 256 * 1024 * 1024;
const MAX_MEMBERS: usize = 100_000;
const MAX_NAME_LENGTH: usize = 4096;
const BLOCK_SIZE: u64 = 512;

#[derive(Error, Debug)]
pub enum ArchiveError {
    #[error("{}: {source}", path.display())]
    File { path: PathBuf, source: io::Error },
    #[error("Content is too large: more than {0}")]
    TooLarge(String),
    #[error("Folder contains a symbolic link: {}", .0.display())]
    Symlink(PathBuf),
    #[error("Several selected files have the same name and would overwrite each other: {}", .0.display())]
    SameName(PathBuf),
    #[error("Unsafe path in archive: {0:?}")]
    UnsafePath(PathBuf),
    #[error("Archive contains a link: {0:?}")]
    Link(PathBuf),
    #[error("Archive contains something other than files and folders: {0:?}")]
    Unsupported(PathBuf),
    #[error("Archive uses a file as a folder: {0:?}")]
    FileAsFolder(PathBuf),
    #[error("Invalid archive: {0}")]
    Invalid(String),
}

fn at(path: &Path) -> impl FnOnce(io::Error) -> ArchiveError + '_ {
    move |source| ArchiveError::File { path: path.to_owned(), source }
}

fn invalid(error: impl ToString) -> ArchiveError {
    ArchiveError::Invalid(error.to_string())
}

fn too_much_data() -> ArchiveError {
    ArchiveError::TooLarge(format!("the maximum of {MAX_ARCHIVE_SIZE} bytes"))
}

/// A file or folder to be stored under `name`.
struct Input {
    path: PathBuf,
    name: PathBuf,
    is_dir: bool,
}

/// Bundles files and directories (recursively), each stored under its own base name.
pub fn build(paths: &[PathBuf]) -> Result<Vec<u8>, ArchiveError> {
    // Everything is checked before any file content is read into memory.
    let inputs = collect(paths)?;
    let mut names = HashSet::new();
    if let Some(input) = inputs.iter().find(|input| !input.is_dir && !names.insert(&input.name)) {
        return Err(ArchiveError::SameName(input.name.clone()));
    }

    let mut tar = Builder::new(LimitedBuffer(Vec::new()));
    tar.sparse(false);
    for Input { path, name, is_dir } in &inputs {
        let result = if *is_dir {
            tar.append_dir(name, path)
        } else {
            tar.append_path_with_name(path, name)
        };
        result.map_err(|e| buffer_error(e, path))?;
    }
    let bytes = tar.into_inner().map_err(|e| buffer_error(e, Path::new("")))?.0;

    // Refuse now what would be refused when reading, instead of after the QR codes are printed.
    check(&bytes)?;
    Ok(bytes)
}

fn collect(paths: &[PathBuf]) -> Result<Vec<Input>, ArchiveError> {
    let mut inputs = Vec::new();
    let mut total_size = 0;
    let mut seen = HashSet::new();

    for path in paths {
        // Selecting the very same path twice is harmless.
        if !seen.insert(std::path::absolute(path).map_err(at(path))?) {
            continue;
        }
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
        // A link that was selected itself is followed.
        let metadata = fs::metadata(path).map_err(at(path))?;
        add(&mut inputs, &mut total_size, path, name, metadata)?;
    }
    Ok(inputs)
}

fn add(
    inputs: &mut Vec<Input>,
    total_size: &mut u64,
    path: &Path,
    name: PathBuf,
    metadata: fs::Metadata,
) -> Result<(), ArchiveError> {
    if metadata.is_symlink() {
        // Following it could silently include files from anywhere.
        return Err(ArchiveError::Symlink(path.to_owned()));
    }
    if !metadata.is_dir() && !metadata.is_file() {
        return Err(ArchiveError::Unsupported(path.to_owned()));
    }
    if inputs.len() >= MAX_MEMBERS {
        return Err(ArchiveError::TooLarge(format!("{MAX_MEMBERS} files and folders")));
    }

    if metadata.is_file() {
        *total_size += metadata.len();
        if *total_size > MAX_ARCHIVE_SIZE as u64 {
            return Err(too_much_data());
        }
        inputs.push(Input { path: path.to_owned(), name, is_dir: false });
        return Ok(());
    }

    if !name.as_os_str().is_empty() {
        inputs.push(Input { path: path.to_owned(), name: name.clone(), is_dir: true });
    }
    let mut children = fs::read_dir(path)
        .and_then(|entries| entries.collect::<io::Result<Vec<_>>>())
        .map_err(at(path))?;
    children.sort_by_key(|child| child.file_name());
    for child in children {
        let path = child.path();
        let metadata = fs::symlink_metadata(&path).map_err(at(&path))?;
        add(inputs, total_size, &path, name.join(child.file_name()), metadata)?;
    }
    Ok(())
}

/// Checking the file sizes beforehand is not enough: tar headers take up space as
/// well, and files can grow in the meantime.
struct LimitedBuffer(Vec<u8>);

impl Write for LimitedBuffer {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.0.len() + data.len() > MAX_ARCHIVE_SIZE {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.0.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn buffer_error(error: io::Error, path: &Path) -> ArchiveError {
    if error.kind() == io::ErrorKind::FileTooLarge {
        too_much_data()
    } else {
        at(path)(error)
    }
}

/// Extracts the archive into `output_dir` and returns the extracted files.
///
/// Everything is checked before the first write, so a refused archive leaves no traces.
pub fn extract(tar_bytes: &[u8], output_dir: &Path) -> Result<Vec<PathBuf>, ArchiveError> {
    let members = check(tar_bytes)?;
    if output_dir.exists() {
        let root = output_dir.canonicalize().map_err(at(output_dir))?;
        for path in members {
            check_existing_symlinks(&root, &path)?;
        }
    }

    fs::create_dir_all(output_dir).map_err(at(output_dir))?;
    let mut extracted = Vec::new();
    for_each_member(tar_bytes, |entry, path, is_dir| {
        let target = output_dir.join(&path);
        if is_dir {
            return fs::create_dir_all(&target).map_err(at(&target));
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(at(parent))?;
        }
        // A new file, so that other hard links to an existing one keep their content.
        if fs::symlink_metadata(&target).is_ok_and(|metadata| !metadata.is_dir()) {
            fs::remove_file(&target).map_err(at(&target))?;
        }
        let mut file = File::create(&target).map_err(at(&target))?;
        io::copy(entry, &mut file).map_err(at(&target))?;
        let mtime = pax_mtime(entry);
        set_metadata(&file, entry.header(), mtime).map_err(at(&target))?;
        extracted.push(target);
        Ok(())
    })?;
    // The same file may occur twice, the last one wins.
    let mut seen = HashSet::new();
    extracted.retain(|path| seen.insert(path.clone()));
    Ok(extracted)
}

/// Refuses paths that lead out of `root` through a symlink that already exists there.
fn check_existing_symlinks(root: &Path, path: &Path) -> Result<(), ArchiveError> {
    let mut current = root.to_owned();
    for part in path.components() {
        current.push(part);
        if fs::symlink_metadata(&current).is_err() {
            break; // does not exist yet
        }
        if !current.canonicalize().is_ok_and(|real| real.starts_with(root)) {
            return Err(ArchiveError::UnsafePath(path.to_owned()));
        }
    }
    Ok(())
}

/// Checks the whole archive and returns the paths of all members.
fn check(tar_bytes: &[u8]) -> Result<Vec<PathBuf>, ArchiveError> {
    if tar_bytes.is_empty() {
        return Err(invalid("empty file"));
    }
    let mut members = Vec::new();
    let mut end = 0;
    for_each_member(tar_bytes, |entry, path, is_dir| {
        if members.len() >= MAX_MEMBERS {
            return Err(invalid(format!("more than {MAX_MEMBERS} files and folders")));
        }
        members.push((path, is_dir));
        end = entry
            .size()
            .checked_next_multiple_of(BLOCK_SIZE)
            .and_then(|size| size.checked_add(entry.raw_file_position()))
            .ok_or_else(|| invalid("invalid size"))?;
        Ok(())
    })?;

    // Anything but zeros after the last member means that something would be dropped silently.
    let rest = usize::try_from(end).ok().and_then(|end| tar_bytes.get(end..));
    if !rest.is_some_and(|rest| rest.iter().all(|&byte| byte == 0)) {
        return Err(invalid("damaged or truncated"));
    }

    let files: HashSet<&Path> =
        members.iter().filter(|(_, is_dir)| !is_dir).map(|(path, _)| path.as_path()).collect();
    for (path, is_dir) in &members {
        let folders = path.ancestors().skip(if *is_dir { 0 } else { 1 });
        if folders.into_iter().any(|folder| files.contains(folder)) {
            return Err(ArchiveError::FileAsFolder(path.clone()));
        }
    }
    Ok(members.into_iter().map(|(path, _)| path).collect())
}

/// Calls `f` with every member, its checked relative path and whether it is a folder.
fn for_each_member(
    tar_bytes: &[u8],
    mut f: impl FnMut(&mut tar::Entry<Cursor<&[u8]>>, PathBuf, bool) -> Result<(), ArchiveError>,
) -> Result<(), ArchiveError> {
    let mut archive = Archive::new(Cursor::new(tar_bytes));
    for entry in archive.entries().map_err(invalid)? {
        let mut entry = entry.map_err(invalid)?;
        if entry.header().entry_type() == EntryType::XGlobalHeader {
            continue;
        }
        let mut name = entry.path().map_err(invalid)?.into_owned();
        // Folders are stored with a slash at the end. Python generates an additional entry
        // without a name for "." itself, which leaves nothing but that slash.
        if entry.header().entry_type() == EntryType::Directory && name.as_os_str() == "/" {
            name = PathBuf::new();
        }
        if name.to_string_lossy().chars().count() > MAX_NAME_LENGTH {
            return Err(invalid("name is too long"));
        }
        let path = relative_path(&name).ok_or_else(|| ArchiveError::UnsafePath(name.clone()))?;

        let is_dir = match entry.header().entry_type() {
            EntryType::Directory if entry.size() != 0 => {
                return Err(invalid(format!("folder has unexpected data: {name:?}")));
            }
            EntryType::Directory => true,
            EntryType::Regular if !is_sparse(&mut entry)? => false,
            EntryType::Symlink | EntryType::Link => return Err(ArchiveError::Link(name)),
            _ => return Err(ArchiveError::Unsupported(name)),
        };
        if !is_dir && path.as_os_str().is_empty() {
            return Err(ArchiveError::UnsafePath(name));
        }
        f(&mut entry, path, is_dir)?;
    }
    Ok(())
}

/// Sparse files in pax format look like regular ones, apart from their extended header.
fn is_sparse(entry: &mut tar::Entry<Cursor<&[u8]>>) -> Result<bool, ArchiveError> {
    for extension in entry.pax_extensions().map_err(invalid)?.into_iter().flatten() {
        if extension.map_err(invalid)?.key_bytes().starts_with(b"GNU.sparse") {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The path without "." parts; `None` unless it stays inside the output folder.
fn relative_path(name: &Path) -> Option<PathBuf> {
    let text = name.to_string_lossy();
    // On Windows, "file.txt:stream" would write to a hidden alternate data stream.
    if text.contains('\0') || (cfg!(windows) && text.contains(':')) {
        return None;
    }
    let mut path = PathBuf::new();
    for component in name.components() {
        match component {
            Component::Normal(part) => path.push(part),
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(path)
}

/// The exact modification time that Python stores in addition to the rounded one.
fn pax_mtime(entry: &mut tar::Entry<Cursor<&[u8]>>) -> Option<Duration> {
    let extensions = entry.pax_extensions().ok()??;
    let mtime = extensions.flatten().find(|extension| extension.key_bytes() == b"mtime")?;
    Duration::try_from_secs_f64(mtime.value().ok()?.parse().ok()?).ok()
}

fn set_metadata(file: &File, header: &tar::Header, mtime: Option<Duration>) -> io::Result<()> {
    let mtime = mtime.or_else(|| header.mtime().ok().map(Duration::from_secs));
    if let Some(mtime) = mtime.and_then(|mtime| UNIX_EPOCH.checked_add(mtime)) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use tar::EntryType::*;

    /// Regular files get the third field as content, everything else as link target.
    fn make_tar(entries: &[(&str, EntryType, &str)]) -> Vec<u8> {
        let mut tar = Builder::new(Vec::new());
        for (name, entry_type, value) in entries {
            let mut header = tar::Header::new_gnu();
            // Written directly: the safe setters refuse "..".
            header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            header.set_entry_type(*entry_type);
            header.set_mode(0o644);
            let data = if entry_type.is_file() { *value } else { "" };
            if !entry_type.is_file() {
                header.as_old_mut().linkname[..value.len()].copy_from_slice(value.as_bytes());
            }
            header.set_size(data.len() as u64);
            header.set_cksum();
            tar.append(&header, data.as_bytes()).unwrap();
        }
        tar.into_inner().unwrap()
    }

    fn assert_refused(tar: &[u8], message: &str) {
        let dir = tempfile::tempdir().unwrap();
        let error = extract(tar, &dir.path().join("out")).unwrap_err().to_string();
        assert!(error.contains(message), "{error:?} instead of {message:?}");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0, "nothing may be written");
    }

    const GOOD: (&str, EntryType, &str) = ("good.txt", Regular, "data");

    #[test]
    fn folder_roundtrip_preserves_structure() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("mein ordner ü");
        let long = "x".repeat(150);
        fs::create_dir_all(folder.join("sub/empty")).unwrap();
        fs::write(folder.join("root.txt"), "root").unwrap();
        fs::write(folder.join("sub").join(&long), "nested").unwrap();
        fs::hard_link(folder.join("root.txt"), folder.join("same.txt")).unwrap();

        let out = dir.path().join("out");
        let files = extract(&build(&[folder.clone(), folder]).unwrap(), &out).unwrap();
        let base = out.join("mein ordner ü");
        assert_eq!(files, [base.join("root.txt"), base.join("same.txt"), base.join("sub").join(&long)]);
        assert_eq!(fs::read_to_string(&files[1]).unwrap(), "root");
        assert_eq!(fs::read_to_string(&files[2]).unwrap(), "nested");
        assert!(base.join("sub/empty").is_dir());
    }

    #[test]
    fn unsafe_members_are_refused() {
        for name in ["../evil", "a/../../evil", "a/../evil", "..", "/evil", "//evil"] {
            for kind in [Regular, Directory] {
                assert_refused(&make_tar(&[GOOD, (name, kind, "")]), "Unsafe path");
            }
        }
        for target in ["good.txt", "../outside", "/etc/passwd"] {
            for kind in [Symlink, Link] {
                assert_refused(&make_tar(&[GOOD, ("link", kind, target)]), "contains a link");
            }
        }
        for kind in [Fifo, Char, Block, Continuous, EntryType::new(b'Z')] {
            assert_refused(&make_tar(&[GOOD, ("special", kind, "")]), "other than files and folders");
        }
    }

    #[test]
    fn sparse_files_are_refused() {
        assert_refused(&make_tar(&[GOOD, ("sparse", GNUSparse, "")]), "Invalid archive");

        let mut tar = Builder::new(Vec::new());
        tar.append_pax_extensions([("GNU.sparse.size", b"1099511627776".as_slice())]).unwrap();
        let mut header = tar::Header::new_ustar();
        header.set_size(4);
        tar.append_data(&mut header, "sparse", b"data".as_slice()).unwrap();
        assert_refused(&tar.into_inner().unwrap(), "other than files and folders");
    }

    #[test]
    fn damaged_archives_are_refused() {
        let tar = make_tar(&[GOOD, ("second.txt", Regular, "data")]);
        let mut damaged_header = tar.clone();
        damaged_header[1024] ^= 0xFF;
        assert_refused(&damaged_header, "Invalid archive");
        assert_refused(&tar[..1024 + 512 + 2], "Invalid archive");
        assert_refused(&[&tar[..], b"trailing"].concat(), "damaged");
        assert_refused(b"no tar at all", "Invalid archive");
        assert_refused(b"", "Invalid archive");
    }

    #[test]
    fn file_used_as_folder_is_refused() {
        for entries in [
            [("x", Regular, ""), ("x/y", Regular, "")],
            [("x/y", Regular, ""), ("x", Regular, "")],
            [("x", Regular, ""), ("x", Directory, "")],
        ] {
            assert_refused(&make_tar(&entries), "file as a folder");
        }
    }

    #[test]
    fn same_file_twice_keeps_the_last_one() {
        let dir = tempfile::tempdir().unwrap();
        let tar = make_tar(&[("a", Regular, "first"), ("a", Regular, "last")]);
        let files = extract(&tar, dir.path()).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(fs::read_to_string(&files[0]).unwrap(), "last");
    }

    #[test]
    fn build_refuses_files_with_the_same_name() {
        let dir = tempfile::tempdir().unwrap();
        let paths = [dir.path().join("a/x.txt"), dir.path().join("b/x.txt")];
        for path in &paths {
            fs::create_dir(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        }
        assert!(matches!(build(&paths), Err(ArchiveError::SameName(_))));
    }

    #[test]
    fn build_refuses_too_much_content() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a", "b"] {
            // Sparse, so this takes no disk space.
            let file = File::create(dir.path().join(name)).unwrap();
            file.set_len(MAX_ARCHIVE_SIZE as u64 / 2 + 1).unwrap();
        }
        assert!(matches!(build(&[dir.path().to_owned()]), Err(ArchiveError::TooLarge(_))));
    }

    #[cfg(unix)]
    #[test]
    fn build_refuses_symlinks_in_folders_but_follows_selected_ones() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("folder");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("real.txt"), "content").unwrap();
        let link = dir.path().join("link.txt");
        symlink("folder/real.txt", &link).unwrap();

        let files = extract(&build(&[link]).unwrap(), &dir.path().join("out")).unwrap();
        assert_eq!(files, [dir.path().join("out/link.txt")]);
        assert!(fs::symlink_metadata(&files[0]).unwrap().is_file());

        symlink("real.txt", folder.join("link")).unwrap();
        assert!(matches!(build(&[folder]), Err(ArchiveError::Symlink(_))));
    }

    #[cfg(unix)]
    #[test]
    fn existing_symlinks_do_not_lead_outside() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let (out, outside) = (dir.path().join("out"), dir.path().join("outside"));
        fs::create_dir(&out).unwrap();
        fs::create_dir(&outside).unwrap();
        symlink(&outside, out.join("dir")).unwrap();
        symlink(outside.join("missing"), out.join("file")).unwrap();

        for name in ["dir/evil.txt", "file"] {
            let result = extract(&make_tar(&[GOOD, (name, Regular, "x")]), &out);
            assert!(matches!(result, Err(ArchiveError::UnsafePath(_))), "{name}");
        }
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        assert!(!out.join("good.txt").exists());
    }
}
