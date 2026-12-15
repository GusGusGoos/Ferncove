use std::fs;
use std::path::{Path, PathBuf};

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
        let root = if let Some(p) = explicit {
            p
        } else {
            let exe = std::env::current_exe().context("locate ferncove-recorder.exe")?;
            let dir = exe
                .parent()
                .ok_or_else(|| anyhow::anyhow!("ferncove-recorder.exe has no parent directory"))?
                .to_path_buf();
            dir
        };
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
        let version: VersionManifest = read_json(&self.version_file).with_context(|| {
            format!(
                "read {}. Reinstall Ferncove Recorder.",
                self.version_file.display()
            )
        })?;
        version.validate_versions()?;
        if check_hashes {
            let want = required_hash("luanti_sha256", &version.luanti_sha256)?;
            let got = sha256_file(&self.luanti_exe)?;
            if got != want {
                anyhow::bail!("luanti.exe hash mismatch; reinstall the full Ferncove Recorder ZIP");
            }
            let want = required_hash("validator_sha256", &version.validator_sha256)?;
            let got = sha256_file(&self.validator)?;
            if got != want {
                anyhow::bail!("ferncove.exe hash mismatch; reinstall the full Ferncove Recorder ZIP");
            }
            let want = required_hash("collector_sha256", &version.collector_sha256)?;
            let exe = self.root.join("ferncove-recorder.exe");
            if !exe.is_file() {
                anyhow::bail!(
                    "ferncove-recorder.exe is missing from {}. Reinstall the full Ferncove Recorder ZIP.",
                    self.root.display()
                );
            }
            let got = sha256_file(&exe)?;
            if got != want {
                anyhow::bail!(
                    "ferncove-recorder.exe hash mismatch; reinstall the full Ferncove Recorder ZIP"
                );
            }
            for m in crate::BUNDLED_MODS {
                let want = version.mods.get(m).filter(|v| !v.is_empty()).ok_or_else(|| {
                    anyhow::anyhow!(
                        "VERSION.json is missing the {m} hash. Reinstall the full Ferncove Recorder ZIP."
                    )
                })?;
                let dir = self.mods_root.join(m);
                let got = tree_hash(&dir)
                    .with_context(|| format!("hash bundled mod {m} at {}", dir.display()))?;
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
                .unwrap_or_else(|| std::env::temp_dir());
            base.join("Ferncove").join("Recorder")
        };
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
            &paths.root,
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
    let mut buf = [0u8; 64 * 1024];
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
    let mut buf = [0u8; 64 * 1024];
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
