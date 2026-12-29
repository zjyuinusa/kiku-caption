//! Takes the catalog's files out of a verified release archive (`.tar.bz2`).
//!
//! The archive itself is downloaded like any other file (pinned URL, size and SHA-256). Here only
//! the members the catalog names are read, each written to the destination the catalog gives —
//! never to a path taken from the archive — through a `*.partial` file that is renamed into place
//! only when its own size and SHA-256 match. Anything else in the archive is skipped unread.

use crate::download::{hex_lower, DownloadError};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use tokio_util::sync::CancellationToken;

/// One file to take out of the archive.
#[derive(Debug, Clone)]
pub(crate) struct Member {
    /// Path inside the archive (`dir/encoder.int8.onnx`), `/`-separated.
    pub path: String,
    pub destination: PathBuf,
    pub sha256: String,
    pub size_bytes: u64,
}

const CHUNK: usize = 1 << 20;

/// Extracts `members` from the bzip2-compressed tar at `archive`. Blocking (run it off the async
/// runtime). `progress` gets the bytes written so far (all members together).
pub(crate) fn extract_tar_bz2(
    archive: &Path,
    members: &[Member],
    cancel: &CancellationToken,
    progress: &dyn Fn(u64),
) -> Result<(), DownloadError> {
    let mut wanted: HashMap<&str, &Member> = members.iter().map(|m| (m.path.as_str(), m)).collect();
    let file = std::fs::File::open(archive)?;
    let mut tar = tar::Archive::new(bzip2::read::BzDecoder::new(std::io::BufReader::new(file)));
    let mut written = 0u64;
    for entry in tar.entries().map_err(corrupt)? {
        if wanted.is_empty() {
            break;
        }
        if cancel.is_cancelled() {
            return Err(DownloadError::Cancelled);
        }
        let mut entry = entry.map_err(corrupt)?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path().map_err(corrupt)?.to_string_lossy().replace('\\', "/");
        let path = path.trim_start_matches("./");
        let Some(member) = wanted.remove(path) else { continue };
        if entry.size() != member.size_bytes {
            return Err(invalid("length", "An archive member does not match the manifest size."));
        }
        let base = written;
        written = base + write_member(&mut entry, member, cancel, &|n| progress(base + n))?;
    }
    if let Some(missing) = wanted.keys().next() {
        tracing::warn!(member = %missing, "archive member not found");
        return Err(invalid("archive", "The archive does not contain every expected file."));
    }
    Ok(())
}

/// Streams one member into `<destination>.partial`, checks it, then renames it into place.
/// Returns its size.
fn write_member(reader: &mut dyn Read, member: &Member, cancel: &CancellationToken, progress: &dyn Fn(u64)) -> Result<u64, DownloadError> {
    if let Some(parent) = member.destination.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let partial = partial_path(&member.destination);
    let _ = std::fs::remove_file(&partial);
    let result = (|| {
        let mut out = std::fs::File::create_new(&partial)?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; CHUNK];
        let mut done = 0u64;
        loop {
            if cancel.is_cancelled() {
                return Err(DownloadError::Cancelled);
            }
            let n = reader.read(&mut buf).map_err(corrupt)?;
            if n == 0 {
                break;
            }
            done += n as u64;
            if done > member.size_bytes {
                return Err(invalid("length", "An archive member does not match the manifest size."));
            }
            hasher.update(&buf[..n]);
            out.write_all(&buf[..n])?;
            progress(done);
        }
        out.flush()?;
        drop(out);
        if done != member.size_bytes {
            return Err(invalid("length", "An archive member does not match the manifest size."));
        }
        if !hex_lower(&hasher.finalize()).eq_ignore_ascii_case(&member.sha256) {
            return Err(invalid("sha256", "An archive member failed SHA-256 verification."));
        }
        let _ = std::fs::remove_file(&member.destination);
        std::fs::rename(&partial, &member.destination)?;
        Ok(done)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    result
}

fn partial_path(destination: &Path) -> PathBuf {
    let mut name = destination.as_os_str().to_os_string();
    name.push(".partial");
    PathBuf::from(name)
}

fn invalid(code: &'static str, message: &str) -> DownloadError {
    DownloadError::Validation { code, message: message.into() }
}

fn corrupt(error: std::io::Error) -> DownloadError {
    tracing::warn!(%error, "archive could not be read");
    invalid("archive", "The archive could not be read.")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A `.tar.bz2` with these `(path, body)` regular files.
    pub(crate) fn tar_bz2(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut tar = tar::Builder::new(Vec::new());
        for (path, body) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            tar.append_data(&mut header, path, *body).unwrap();
        }
        let raw = tar.into_inner().unwrap();
        let mut bz = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
        bz.write_all(&raw).unwrap();
        bz.finish().unwrap()
    }

    pub(crate) fn sha(bytes: &[u8]) -> String {
        hex_lower(&Sha256::digest(bytes))
    }

    fn member(dir: &Path, path: &str, body: &[u8]) -> Member {
        Member {
            path: path.into(),
            destination: dir.join("out").join(path.rsplit('/').next().unwrap()),
            sha256: sha(body),
            size_bytes: body.len() as u64,
        }
    }

    #[test]
    fn named_members_are_written_to_their_catalog_paths_and_the_rest_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("m.tar.bz2");
        std::fs::write(&archive, tar_bz2(&[("m/a.onnx", b"aaaa"), ("m/test.wav", b"skip"), ("m/tokens.txt", b"tt")])).unwrap();
        let members = [member(dir.path(), "m/a.onnx", b"aaaa"), member(dir.path(), "m/tokens.txt", b"tt")];
        let seen = std::sync::Mutex::new(0u64);
        extract_tar_bz2(&archive, &members, &CancellationToken::new(), &|n| *seen.lock().unwrap() = n).unwrap();
        assert_eq!(std::fs::read(dir.path().join("out/a.onnx")).unwrap(), b"aaaa");
        assert_eq!(std::fs::read(dir.path().join("out/tokens.txt")).unwrap(), b"tt");
        assert!(!dir.path().join("out/test.wav").exists());
        assert_eq!(*seen.lock().unwrap(), 6);
    }

    #[test]
    fn a_member_with_the_wrong_hash_or_a_missing_member_fails_and_leaves_no_partial() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("m.tar.bz2");
        std::fs::write(&archive, tar_bz2(&[("m/a.onnx", b"aaaa")])).unwrap();
        let mut bad = member(dir.path(), "m/a.onnx", b"aaaa");
        bad.sha256 = sha(b"bbbb");
        let err = extract_tar_bz2(&archive, &[bad], &CancellationToken::new(), &|_| {}).unwrap_err();
        assert!(matches!(err, DownloadError::Validation { code: "sha256", .. }));
        assert!(!dir.path().join("out/a.onnx").exists() && !dir.path().join("out/a.onnx.partial").exists());

        let missing = member(dir.path(), "m/b.onnx", b"b");
        let err = extract_tar_bz2(&archive, &[missing], &CancellationToken::new(), &|_| {}).unwrap_err();
        assert!(matches!(err, DownloadError::Validation { code: "archive", .. }));
    }

    #[test]
    fn garbage_is_reported_as_an_unreadable_archive() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("m.tar.bz2");
        std::fs::write(&archive, b"not an archive").unwrap();
        let err = extract_tar_bz2(&archive, &[member(dir.path(), "m/a.onnx", b"a")], &CancellationToken::new(), &|_| {}).unwrap_err();
        assert!(matches!(err, DownloadError::Validation { code: "archive", .. }));
    }
}
