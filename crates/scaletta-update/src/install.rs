use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use crate::error::{Error, Result};
use crate::version::Version;

/// How the running program got where it is, which decides how to update it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallKind {
    /// A downloaded release, copied somewhere such as `/usr/local/bin`.
    Release,
    /// Built with `cargo install`, into `~/.cargo/bin`.
    Cargo,
    /// Run straight from a build folder (`target/debug` or `target/release`).
    BuildFolder,
}

/// Guesses the [`InstallKind`] from where the program is.
pub fn install_kind(program: &Path) -> InstallKind {
    let folders: Vec<&std::ffi::OsStr> = program
        .parent()
        .into_iter()
        .flat_map(Path::components)
        .filter_map(|component| match component {
            Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect();
    match folders.as_slice() {
        [.., cargo, bin] if *cargo == ".cargo" && *bin == "bin" => InstallKind::Cargo,
        [.., target, profile]
            if *target == "target" && (*profile == "debug" || *profile == "release") =>
        {
            InstallKind::BuildFolder
        }
        _ => InstallKind::Release,
    }
}

/// Puts a new program in place of the running one.
///
/// [`Install::prepare`] creates an empty file next to the program before
/// anything is downloaded, so a missing permission shows up at once.
/// [`Install::finish`] fills it, checks that it runs, and renames it over
/// the old program. A rename within one folder replaces the file in a single
/// step: anything that starts scaletta (a scheduled run, say) gets either
/// the old program or the new one, never half of one.
///
/// Replacing the program while it runs is fine on Linux and macOS. The
/// running process keeps the old file open; the name now points to the new
/// one.
///
/// If `finish` is never reached, or fails, dropping the value deletes the
/// half-made file. That is `Drop`, which works like a C++ destructor.
pub struct Install {
    program: PathBuf,
    temporary: PathBuf,
    finished: bool,
}

impl Install {
    pub fn prepare(program: &Path) -> Result<Install> {
        let folder = program.parent().unwrap_or(Path::new("."));
        let temporary = folder.join(format!(".scaletta-update-{}", std::process::id()));
        let _ = fs::remove_file(&temporary);

        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // Anyone may run it, only its owner may change it, the same as
            // `install` gives the program in /usr/local/bin.
            options.mode(0o755);
        }
        match options.open(&temporary) {
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::PermissionDenied => {
                return Err(Error::NoPermission {
                    path: program.to_path_buf(),
                });
            }
            Err(source) => {
                return Err(Error::File {
                    action: "create",
                    path: temporary,
                    source,
                });
            }
        }
        Ok(Install {
            program: program.to_path_buf(),
            temporary,
            finished: false,
        })
    }

    /// Writes `contents` as the new program and swaps it in, after checking
    /// that `<new program> --version` prints `scaletta <expected>`.
    pub fn finish(mut self, contents: &[u8], expected: Version) -> Result<()> {
        let write_error = |source| Error::File {
            action: "write",
            path: self.temporary.clone(),
            source,
        };
        let mut file = fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&self.temporary)
            .map_err(write_error)?;
        file.write_all(contents).map_err(write_error)?;
        file.sync_all().map_err(write_error)?;
        // Linux refuses to start a program that is still open for writing.
        drop(file);

        let output = run_version(&self.temporary)
            .map_err(|error| Error::BrokenDownload(error.to_string()))?;
        let reported = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let wanted = format!("scaletta {expected}");
        if !output.status.success() || reported != wanted {
            return Err(Error::BrokenDownload(format!(
                "it reports {reported:?} instead of {wanted:?}"
            )));
        }

        fs::rename(&self.temporary, &self.program).map_err(|source| Error::File {
            action: "replace",
            path: self.program.clone(),
            source,
        })?;
        self.finished = true;
        Ok(())
    }
}

/// Runs `<program> --version`.
///
/// Linux refuses to start a file that some process still has open for
/// writing ("text file busy"). Our own handle is closed by then, but another
/// thread that starts a program at the same moment briefly holds a copy of
/// every open file. So a busy file is tried again a few times.
fn run_version(program: &Path) -> std::io::Result<std::process::Output> {
    let mut attempts = 0;
    loop {
        match Command::new(program).arg("--version").output() {
            Err(error) if error.kind() == ErrorKind::ExecutableFileBusy && attempts < 10 => {
                attempts += 1;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            result => return result,
        }
    }
}

impl Drop for Install {
    fn drop(&mut self) {
        if !self.finished {
            let _ = fs::remove_file(&self.temporary);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    /// A stand-in for the program: a shell script that prints a version.
    fn fake_program(reports: &str) -> Vec<u8> {
        format!("#!/bin/sh\necho '{reports}'\n").into_bytes()
    }

    fn files_in(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn tells_releases_from_builds() {
        let kind = |path: &str| install_kind(Path::new(path));
        assert_eq!(kind("/usr/local/bin/scaletta"), InstallKind::Release);
        assert_eq!(kind("/home/al/bin/scaletta"), InstallKind::Release);
        assert_eq!(kind("/home/al/.cargo/bin/scaletta"), InstallKind::Cargo);
        assert_eq!(
            kind("/src/scaletta/target/release/scaletta"),
            InstallKind::BuildFolder
        );
        assert_eq!(
            kind("/src/scaletta/target/debug/scaletta"),
            InstallKind::BuildFolder
        );
    }

    #[cfg(unix)]
    #[test]
    fn replaces_the_program_and_leaves_nothing_behind() {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("scaletta");
        fs::write(&program, fake_program("scaletta 0.2.0")).unwrap();

        let install = Install::prepare(&program).unwrap();
        install
            .finish(&fake_program("scaletta 0.3.0"), version("0.3.0"))
            .unwrap();

        assert_eq!(fs::read(&program).unwrap(), fake_program("scaletta 0.3.0"));
        assert_eq!(files_in(folder.path()), ["scaletta"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_program_that_reports_the_wrong_version_is_not_installed() {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("scaletta");
        fs::write(&program, b"old").unwrap();

        let install = Install::prepare(&program).unwrap();
        let error = install
            .finish(&fake_program("scaletta 0.2.9"), version("0.3.0"))
            .unwrap_err();

        assert!(matches!(error, Error::BrokenDownload(_)), "{error}");
        assert_eq!(fs::read(&program).unwrap(), b"old");
        assert_eq!(files_in(folder.path()), ["scaletta"]);
    }

    #[test]
    fn giving_up_before_finishing_removes_the_half_made_file() {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("scaletta");
        fs::write(&program, b"old").unwrap();

        let install = Install::prepare(&program).unwrap();
        assert_eq!(files_in(folder.path()).len(), 2);
        drop(install);
        assert_eq!(files_in(folder.path()), ["scaletta"]);
    }
}
