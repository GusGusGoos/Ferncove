use std::fs;
use std::path::{Path, PathBuf};
use std::thread;

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::model::{read_json, VersionManifest};

#[derive(Clone, Debug)]
pub struct BundlePaths {
    pub root: PathBuf,
    pub luanti_root: PathBuf,
    pub luanti_exe: PathBuf,
    pub validator: PathBuf,
    pub version_file: PathBuf,
    pub mods_root: PathBuf,
}

impl BundlePaths {
    pub fn resolve(explicit: Option<PathBuf>) -> Result<Self> {
        let mut root = if let Some(p) = explicit {
            p
        } else {
            let exe = std::env::current_exe().context("locate ferncove-recorder.exe")?;
            let dir = exe
                .parent()
                .ok_or_else(|| anyhow::anyhow!("ferncove-recorder.exe has no parent directory"))?
                .to_path_buf();
            dir
        };
        if let Ok(canon) = fs::canonicalize(&root) {
            root = crate::runner::strip_verbatim(&canon);
        }
        let paths = Self {
            luanti_root: root.join("luanti"),
            luanti_exe: root.join("luanti").join("bin").join("luanti.exe"),
            validator: root.join("tools").join("ferncove.exe"),
            version_file: root.join("VERSION.json"),
            mods_root: root.join("luanti").join("mods"),
            root,
        };
        Ok(paths)
    }

    pub fn verify(&self, check_hashes: bool) -> Result<VersionManifest> {
        if !self.luanti_exe.is_file() {
            anyhow::bail!(
                "Luanti is missing at {}. Run the installer or the staging script.",
                self.luanti_exe.display()
            );
        }
        if !self.validator.is_file() {
            anyhow::bail!(
                "The dataset validator is missing at {}.",
                self.validator.display()
            );
        }
        for m in crate::BUNDLED_MODS {
            let dir = self.mods_root.join(m);
            if !dir.is_dir() {
                anyhow::bail!("bundled mod {m} is missing at {}", dir.display());
            }
        }
        if self.mods_root.is_dir() {
            for entry in fs::read_dir(&self.mods_root)
                .with_context(|| format!("list {}", self.mods_root.display()))?
            {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().to_string();
                if entry.file_type()?.is_dir() {
                    if !crate::BUNDLED_MODS.contains(&name.as_str()) {
                        anyhow::bail!(
                            "unexpected bundled mod {name} at {}; reinstall the full Ferncove Recorder ZIP",
                            entry.path().display()
                        );
                    }
                } else if name != "mods_here.txt" {
                    anyhow::bail!(
                        "unexpected file {name} in {}; reinstall the full Ferncove Recorder ZIP",
                        self.mods_root.display()
                    );
                }
            }
        }
        let version: VersionManifest = read_json(&self.version_file).with_context(|| {
            format!(
                "read {}. Reinstall Ferncove Recorder.",
                self.version_file.display()
            )
        })?;
        version.validate_versions()?;
        if check_hashes {
            // Hash independent files and mod trees in parallel; the reads are
            // read-only and results are still checked in the original order.
            let luanti_path = self.luanti_exe.clone();
            let h_luanti = thread::spawn(move || {
                sha256_file(&luanti_path).map_err(|e| format!("{e:#}"))
            });
            let validator_path = self.validator.clone();
            let h_validator = thread::spawn(move || {
                sha256_file(&validator_path).map_err(|e| format!("{e:#}"))
            });
            let exe = self.root.join("ferncove-recorder.exe");
            let exe_path = exe.clone();
            let h_exe = thread::spawn(move || {
                sha256_file(&exe_path).map_err(|e| format!("{e:#}"))
            });
            let mod_handles: Vec<(String, PathBuf, thread::JoinHandle<Result<String, String>>)> =
                crate::BUNDLED_MODS
                    .iter()
                    .map(|&m| {
                        let dir = self.mods_root.join(m);
                        let thread_dir = dir.clone();
                        let handle = thread::spawn(move || {
                            tree_hash(&thread_dir).map_err(|e| format!("{e:#}"))
                        });
                        (m.to_string(), dir, handle)
                    })
                    .collect();

            // Join every worker before reporting the first error so no hashing
            // thread outlives verify().
            let got_luanti = join_hash(h_luanti, "luanti.exe");
            let got_validator = join_hash(h_validator, "ferncove.exe");
            let got_exe = join_hash(h_exe, "ferncove-recorder.exe");
            let got_mods: Vec<(String, Result<String>)> = mod_handles
                .into_iter()
                .map(|(m, dir, handle)| {
                    let result = match handle.join() {
                        Ok(Ok(v)) => Ok(v),
                        Ok(Err(e)) => Err(anyhow::anyhow!(
                            "hash bundled mod {m} at {}: {e}",
                            dir.display()
                        )),
                        Err(_) => Err(anyhow::anyhow!(
                            "hash bundled mod {m} at {}: hash worker panicked",
                            dir.display()
                        )),
                    };
                    (m, result)
                })
                .collect();

            let want = required_hash("luanti_sha256", &version.luanti_sha256)?;
            let got = got_luanti?;
            if got != want {
                anyhow::bail!("luanti.exe hash mismatch; reinstall the full Ferncove Recorder ZIP");
            }
            let want = required_hash("validator_sha256", &version.validator_sha256)?;
            let got = got_validator?;
            if got != want {
                anyhow::bail!("ferncove.exe hash mismatch; reinstall the full Ferncove Recorder ZIP");
            }
            let want = required_hash("collector_sha256", &version.collector_sha256)?;
            if !exe.is_file() {
                anyhow::bail!(
                    "ferncove-recorder.exe is missing from {}. Reinstall the full Ferncove Recorder ZIP.",
                    self.root.display()
                );
            }
            let got = got_exe?;
            if got != want {
                anyhow::bail!(
                    "ferncove-recorder.exe hash mismatch; reinstall the full Ferncove Recorder ZIP"
                );
            }
            for (m, result) in got_mods {
                let want = version.mods.get(&m).filter(|v| !v.is_empty()).ok_or_else(|| {
                    anyhow::anyhow!(
                        "VERSION.json is missing the {m} hash. Reinstall the full Ferncove Recorder ZIP."
                    )
                })?;
                let got = result?;
                if &got != want {
                    anyhow::bail!(
                        "bundled mod {m} hash mismatch; reinstall the full Ferncove Recorder ZIP"
                    );
                }
            }
        }
        Ok(version)
    }
}

fn join_hash(
    handle: thread::JoinHandle<Result<String, String>>,
    what: &str,
) -> Result<String> {
    match handle.join() {
        Ok(Ok(hash)) => Ok(hash),
        Ok(Err(e)) => anyhow::bail!("hash {what}: {e}"),
        Err(_) => anyhow::bail!("hash {what}: hash worker panicked"),
    }
}

fn required_hash<'a>(name: &str, value: &'a Option<String>) -> Result<&'a str> {
    match value {
        Some(v) if !v.is_empty() => Ok(v.as_str()),
        _ => anyhow::bail!(
            "VERSION.json is missing the {name} hash. Reinstall the full Ferncove Recorder ZIP."
        ),
    }
}

#[derive(Clone, Debug)]
pub struct DataPaths {
    pub root: PathBuf,
    pub worlds: PathBuf,
    pub sessions: PathBuf,
    pub logs: PathBuf,
    pub config: PathBuf,
    pub exports: PathBuf,
    pub cache: PathBuf,
    pub tmp: PathBuf,
}

impl DataPaths {
    pub fn resolve(explicit: Option<PathBuf>) -> Result<Self> {
        let root = if let Some(p) = explicit {
            p
        } else {
            let base = std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .ok_or_else(|| anyhow::anyhow!("LOCALAPPDATA is not set; pass --data-dir"))?;
            base.join("Ferncove").join("Recorder")
        };
        fs::create_dir_all(&root)
            .with_context(|| format!("create {}", root.display()))?;
        let root = fs::canonicalize(&root)
            .with_context(|| format!("canonicalize {}", root.display()))?;
        let root = crate::runner::strip_verbatim(&root);
        let paths = Self {
            worlds: root.join("worlds"),
            sessions: root.join("sessions"),
            logs: root.join("logs"),
            config: root.join("config"),
            exports: root.join("exports"),
            cache: root.join("cache"),
            tmp: root.join("tmp"),
            root,
        };
        for d in [
            &paths.worlds,
            &paths.sessions,
            &paths.logs,
            &paths.config,
            &paths.exports,
            &paths.cache,
            &paths.tmp,
        ] {
            fs::create_dir_all(d).with_context(|| format!("create {}", d.display()))?;
        }
        Ok(paths)
    }

    pub fn profile(&self) -> PathBuf {
        self.root.join("profile.json")
    }

    pub fn app_config(&self) -> PathBuf {
        self.root.join("config.json")
    }

    pub fn lock(&self) -> PathBuf {
        self.root.join("app.lock")
    }
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut hasher = Sha256::new();
    let mut f = fs::File::open(path)?;
    let mut buf = [0u8; 256 * 1024];
    loop {
        let n = std::io::Read::read(&mut f, &mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub fn tree_hash(dir: &Path) -> Result<String> {
    let mut files = Vec::new();
    for entry in WalkDir::new(dir).sort_by_file_name() {
        let entry = entry?;
        if entry.file_type().is_file() {
            let rel = entry
                .path()
                .strip_prefix(dir)
                .unwrap_or(entry.path())
                .to_string_lossy()
                .replace('\\', "/");
            files.push((rel, entry.path().to_path_buf()));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 256 * 1024];
    for (rel, path) in files {
        hasher.update(rel.as_bytes());
        hasher.update([0u8]);
        let mut f = fs::File::open(&path)?;
        loop {
            let n = std::io::Read::read(&mut f, &mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub fn open_in_explorer(path: &Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer.exe").arg(path).spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}

pub fn reveal_in_explorer(path: &Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer.exe")
            .arg(format!("/select,{}", path.display()))
            .spawn();
    }
    #[cfg(not(windows))]
    {
        if let Some(parent) = path.parent() {
            open_in_explorer(parent);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::new_uuid;
    use std::collections::BTreeMap;

    fn write_bundle_fixture(root: &Path) -> VersionManifest {
        fs::create_dir_all(root.join("luanti").join("bin")).unwrap();
        fs::write(root.join("luanti").join("bin").join("luanti.exe"), b"luanti-bin").unwrap();
        fs::create_dir_all(root.join("tools")).unwrap();
        fs::write(root.join("tools").join("ferncove.exe"), b"validator-bin").unwrap();
        fs::write(root.join("ferncove-recorder.exe"), b"recorder-bin").unwrap();
        let mut mods = BTreeMap::new();
        for m in crate::BUNDLED_MODS {
            let dir = root.join("luanti").join("mods").join(m);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("init.lua"), format!("-- {m}\n")).unwrap();
            mods.insert(m.to_string(), tree_hash(&dir).unwrap());
        }
        fs::write(root.join("luanti").join("mods").join("mods_here.txt"), b"mods").unwrap();
        let version = VersionManifest {
            format: 1,
            release: "0.1.0".into(),
            luanti: crate::LUANTI_VERSION.into(),
            mineclonia: crate::MINECLONIA_VERSION.into(),
            collector_protocol: crate::COLLECTOR_PROTOCOL,
            recorder_schema: crate::RECORDER_SCHEMA,
            bundle_format: crate::BUNDLE_FORMAT,
            luanti_sha256: Some(sha256_file(&root.join("luanti").join("bin").join("luanti.exe")).unwrap()),
            validator_sha256: Some(sha256_file(&root.join("tools").join("ferncove.exe")).unwrap()),
            collector_sha256: Some(sha256_file(&root.join("ferncove-recorder.exe")).unwrap()),
            mods,
        };
        fs::write(
            root.join("VERSION.json"),
            serde_json::to_vec_pretty(&version).unwrap(),
        )
        .unwrap();
        version
    }

    #[test]
    fn verify_hashes_files_and_mods_and_rejects_tampering() {
        let root = std::env::temp_dir().join(format!("ferncove-paths-test-{}", new_uuid()));
        fs::create_dir_all(&root).unwrap();
        write_bundle_fixture(&root);
        let bundle = BundlePaths::resolve(Some(root.clone())).unwrap();
        assert!(bundle.verify(true).is_ok());
        // Tamper with a mod file.
        fs::write(
            root.join("luanti").join("mods").join("miniagi_bridge").join("init.lua"),
            b"changed",
        )
        .unwrap();
        let err = bundle.verify(true).unwrap_err();
        assert!(format!("{err:#}").contains("hash mismatch"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn verify_rejects_unexpected_mods_and_observer() {
        let root = std::env::temp_dir().join(format!("ferncove-paths-test-{}", new_uuid()));
        fs::create_dir_all(&root).unwrap();
        write_bundle_fixture(&root);
        let extra = root.join("luanti").join("mods").join("ferncove_observer");
        fs::create_dir_all(&extra).unwrap();
        let bundle = BundlePaths::resolve(Some(root.clone())).unwrap();
        let err = bundle.verify(false).unwrap_err();
        let text = format!("{err:#}");
        assert!(text.contains("unexpected bundled mod"));
        assert!(text.contains("ferncove_observer"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn data_root_is_absolute_and_canonical() {
        let root = std::env::temp_dir().join(format!("ferncove-paths-data-{}", new_uuid()));
        let data = DataPaths::resolve(Some(root.clone())).unwrap();
        let expected = crate::runner::strip_verbatim(&fs::canonicalize(&root).unwrap());
        assert_eq!(data.root, expected);
        assert!(data.worlds.is_dir() && data.tmp.is_dir());
        let _ = fs::remove_dir_all(&root);
    }
}
