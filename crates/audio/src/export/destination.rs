//! Stage copies on the target filesystem. A failed encoder or a full disk must leave the
//! original, the old destination and any simultaneous export untouched.
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs,
    io::ErrorKind,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use tempfile::{Builder, NamedTempFile};
use xdm100_core::recording::recordings_dir;

/// An output can be replaced while a long conversion is running.
#[derive(Debug, PartialEq, Eq)]
struct Existing {
    id: (u64, u64),
    changed: (i64, i64),
}

fn existing(path: &Path) -> Result<Option<Existing>> {
    let file = match fs::symlink_metadata(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(file.is_file() && file.nlink() == 1, "Choose a regular file, not a link or folder.");
    Ok(Some(Existing { id: (file.dev(), file.ino()), changed: (file.ctime(), file.ctime_nsec()) }))
}

pub(super) struct Destination {
    pub file: NamedTempFile,
    path: PathBuf,
    before: Option<Existing>,
}

impl Destination {
    pub fn new(source: &Path, output: &Path) -> Result<Self> {
        Self::outside(source, output, &recordings_dir()?)
    }

    fn outside(source: &Path, output: &Path, library: &Path) -> Result<Self> {
        let source = fs::metadata(source).context("read the original")?;
        let name = output.file_name().context("Choose a filename for the copy.")?;
        let output = std::path::absolute(output)?;
        let parent = output.parent().context("Choose a folder for the copy.")?;
        // Even if the whole Library has just been moved, a delayed copy must not
        // create it again or leave an empty folder for a previously trashed take.
        let root = std::path::absolute(library)?;
        ensure!(!parent.starts_with(&root), "Save the copy outside the recording Library.");
        let library = if root.try_exists()? { root.canonicalize()? } else { root };
        let check = |dir: &Path| -> Result<()> {
            ensure!(!dir.starts_with(&library), "Save the copy outside the recording Library.");
            Ok(())
        };
        // Check the existing ancestor first, so a late export cannot recreate a trashed folder.
        for ancestor in parent.ancestors() {
            if ancestor.try_exists()? {
                check(&ancestor.canonicalize()?)?;
                break;
            }
        }
        fs::create_dir_all(parent)?;
        let parent = parent.canonicalize()?;
        check(&parent)?;
        let path = parent.join(name);
        let before = existing(&path)?;
        if before.as_ref().is_some_and(|file| file.id == (source.dev(), source.ino())) {
            bail!("Choose a different filename. A copy cannot replace the original.");
        }
        let file = Builder::new().prefix(".xdm100-copy-").tempfile_in(&parent)
            .with_context(|| format!("start a copy in {}", parent.display()))?;
        Ok(Self { file, path, before })
    }

    pub fn publish(self) -> Result<()> {
        self.file.as_file().sync_all().context("finish writing the copy")?;
        // persist_noclobber covers a new file. For an existing destination a plain
        // check followed by rename races another CLI or window finishing at once.
        // Hold the old inode only across this final check and replace.
        let _held = if self.before.is_some() {
            let file = fs::File::open(&self.path).context("check the previous copy")?;
            file.try_lock().context("The destination is in use. Choose a different filename.")?;
            Some(file)
        } else {
            None
        };
        ensure!(existing(&self.path)? == self.before, "The destination changed while saving. Choose a different filename.");
        // tempfile handles same-filesystem atomic rename and removes unfinished output on drop.
        let result = if self.before.is_none() {
            self.file.persist_noclobber(&self.path)
        } else {
            self.file.persist(&self.path)
        };
        result.with_context(|| format!("save {}", self.path.display()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, os::unix::fs::symlink};

    #[test]
    fn copies_protect_inputs_aliases_and_other_recordings() {
        let root = tempfile::tempdir().unwrap();
        let original = root.path().join("original.wav");
        let library = root.path().join("recordings");
        let call = library.join("call");
        fs::create_dir_all(&call).unwrap();
        fs::write(&original, "original").unwrap();
        let other = call.join("transcript.json");
        fs::write(&other, "other").unwrap();
        let alias = root.path().join("link");
        symlink(&library, &alias).unwrap();
        let hard_link = root.path().join("hard-link.wav");
        fs::hard_link(&other, &hard_link).unwrap();
        let link = root.path().join("alias.wav");
        symlink(&original, &link).unwrap();
        for output in [
            original.clone(), root.path().join("./original.wav"), library.join("../original.wav"), link, hard_link,
            other.clone(), alias.join("call/you.wav"), alias.join("gone/recording.json"),
        ] {
            assert!(Destination::outside(&original, &output, &library).is_err(), "{output:?}");
        }
        assert!(!library.join("gone").exists());
        assert_eq!(fs::read(original).unwrap(), b"original");
        assert_eq!(fs::read(other).unwrap(), b"other");
    }

    #[test]
    fn interrupted_or_superseded_copies_never_replace_an_existing_file() {
        let root = tempfile::tempdir().unwrap();
        let original = root.path().join("source.wav");
        fs::write(&original, "original").unwrap();
        let output = root.path().join("copy");
        let start = || Destination::outside(&original, &output, &root.path().join("library")).unwrap();
        for prior in [false, true] {
            if prior {
                fs::write(&output, "previous").unwrap();
            }
            let mut first = start();
            first.file.write_all(b"first").unwrap();
            let mut second = start();
            second.file.write_all(b"other").unwrap();
            let mut dropped = start();
            dropped.file.write_all(b"partial").unwrap();
            drop(dropped);
            if prior {
                assert_eq!(fs::read(&output).unwrap(), b"previous");
            } else {
                assert!(!output.exists());
            }
            first.publish().unwrap();
            assert!(second.publish().is_err());
            assert_eq!(fs::read(&output).unwrap(), b"first");
        }
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
    }

    #[test]
    fn simultaneous_replacements_have_only_one_winner() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.wav");
        let output = dir.path().join("finished.wav");
        let library = dir.path().join("library");
        fs::write(&original, b"original").unwrap();
        fs::write(&output, b"previous").unwrap();
        let together = std::sync::Barrier::new(2);
        let copy = |bytes: &'static [u8]| {
            let mut dest = Destination::outside(&original, &output, &library).unwrap();
            dest.file.write_all(bytes).unwrap();
            together.wait();
            dest.publish().ok().map(|()| bytes)
        };
        let (a, b) = std::thread::scope(|scope| {
            let a = scope.spawn(|| copy(b"audio"));
            let b = scope.spawn(|| copy(b"text"));
            (a.join().unwrap(), b.join().unwrap())
        });
        assert_eq!(fs::read(output).unwrap(), a.xor(b).expect("only one copy may replace the old file"));
        assert_eq!(fs::read(&original).unwrap(), b"original");
        assert!(Destination::outside(&original, &library.join("missing/take.wav"), &library).is_err());
        assert!(!library.exists());
    }
}
