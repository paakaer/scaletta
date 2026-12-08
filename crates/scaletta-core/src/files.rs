use std::fs;
use std::io::{self, Write};
use std::path::Path;

/// Writes a file so that it is either the old version or the new one, never
/// something in between.
///
/// The contents go to a temporary file next to the target, which is then
/// renamed over it. A rename replaces the file in one step, so a crash or a
/// full disk halfway through leaves the previous file untouched. Missing
/// folders are created.
///
/// With `private`, the file can be read and written only by the current
/// user. This applies on Unix; other systems keep their defaults.
pub fn write_atomic(path: &Path, contents: &[u8], private: bool) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }

    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = Path::new(&temporary);
    // Remove a leftover so the file is created fresh, with our permissions.
    let _ = fs::remove_file(temporary);

    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = private;

    let mut file = options.open(temporary)?;
    file.write_all(contents)?;
    file.sync_all()?;
    drop(file); // Close it before renaming, which some systems require.
    fs::rename(temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_folders_and_replaces_the_file_without_leftovers() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a").join("b").join("data.json");

        write_atomic(&path, b"one", false).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"one");
        write_atomic(&path, b"two", false).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");

        let names: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["data.json"]);
    }

    #[cfg(unix)]
    #[test]
    fn private_files_are_readable_only_by_their_owner() {
        use std::os::unix::fs::PermissionsExt;

        let folder = tempfile::tempdir().unwrap();
        let private = folder.path().join("private");
        write_atomic(&private, b"x", true).unwrap();

        let mode = fs::metadata(&private).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
