//! Small shared helpers: hashing, time, atomic writes, capped reads.

use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Read, Write};
use std::path::Path;

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};

/// Current UTC time as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn now_utc() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// Lowercase hex SHA-256 of a byte slice.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    format!("{:x}", h.finalize())
}

/// Stream a file through SHA-256 without loading it into memory.
pub fn sha256_file(path: &Path) -> Result<(u64, String)> {
    let mut f = fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        h.update(&buf[..n]);
    }
    Ok((total, format!("{:x}", h.finalize())))
}

/// True when `s` is exactly 64 hexadecimal characters.
pub fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Lowercase a hex string.
pub fn normalize_hex(s: &str) -> String {
    s.to_ascii_lowercase()
}

/// Atomically replace `path` with `bytes`: write a sibling temp file, sync,
/// then rename. The temp file never leaves the destination directory.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "path has no parent directory")
    })?;
    fs::create_dir_all(parent)?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let tmp = parent.join(format!(".{name}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let result = (|| -> io::Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        match fs::rename(&tmp, path) {
            Ok(()) => Ok(()),
            Err(first) => {
                // Windows can refuse to replace an existing file (for example
                // while a scanner briefly holds it open). Never remove the old
                // file before the replacement exists: move it aside to a
                // backup, install the new file, then drop the backup. On
                // failure restore the old file.
                if !path.exists() {
                    return Err(first);
                }
                let backup = parent.join(format!(".{name}.{}.bak", uuid::Uuid::new_v4().simple()));
                fs::rename(path, &backup)?;
                match fs::rename(&tmp, path) {
                    Ok(()) => {
                        let _ = fs::remove_file(&backup);
                        Ok(())
                    }
                    Err(second) => {
                        let _ = fs::rename(&backup, path);
                        Err(second)
                    }
                }
            }
        }
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Read a whole text file, refusing anything larger than `max_bytes`.
pub fn read_capped_to_string(path: &Path, max_bytes: usize) -> Result<String> {
    let f = fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut buf = Vec::new();
    let cap = (max_bytes as u64).saturating_add(1);
    f.take(cap)
        .read_to_end(&mut buf)
        .with_context(|| format!("read {}", path.display()))?;
    if buf.len() > max_bytes {
        bail!(
            "{} is larger than the {} byte cap",
            path.display(),
            max_bytes
        );
    }
    // Strip a UTF-8 BOM in place so the decoded String is not copied again.
    if buf.starts_with(&[0xEF, 0xBB, 0xBF]) {
        buf.drain(..3);
    }
    let text = String::from_utf8(buf).with_context(|| format!("{} is not UTF-8", path.display()))?;
    Ok(text)
}

pub fn strip_bom(s: &str) -> &str {
    s.strip_prefix('\u{feff}').unwrap_or(s)
}

/// Outcome of one bounded line read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CappedLine {
    Eof,
    Line,
    TooLong,
}

/// Read one line (including its trailing `\n` when present) into `out`
/// without ever buffering more than `max` bytes. A line longer than `max` is
/// drained and reported as `TooLong`; `out` must not be used in that case.
pub fn read_line_capped<R: BufRead>(
    reader: &mut R,
    out: &mut Vec<u8>,
    max: usize,
) -> io::Result<CappedLine> {
    out.clear();
    let mut overflow = false;
    let mut saw_any = false;
    loop {
        let buf = match reader.fill_buf() {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if buf.is_empty() {
            if !saw_any {
                return Ok(CappedLine::Eof);
            }
            return Ok(if overflow {
                CappedLine::TooLong
            } else {
                CappedLine::Line
            });
        }
        saw_any = true;
        let (take_len, found_nl) = match buf.iter().position(|&b| b == b'\n') {
            Some(p) => (p + 1, true),
            None => (buf.len(), false),
        };
        if !overflow {
            if out.len() + take_len > max {
                overflow = true;
                out.clear();
            } else {
                out.extend_from_slice(&buf[..take_len]);
            }
        }
        reader.consume(take_len);
        if found_nl {
            return Ok(if overflow {
                CappedLine::TooLong
            } else {
                CappedLine::Line
            });
        }
    }
}
