// SPDX-License-Identifier: GPL-3.0-or-later
//! SigmaOS-kernel-version-selection: real installed-kernel inventory.
//!
//! Scans a boot directory (`SIGMAOS_BOOT_DIR`, default `/boot`) for
//! kernel images and their matching initrds/configs — both Debian
//! naming (`vmlinuz-X`, `initrd.img-X`, `config-X`) and Arch naming
//! (`vmlinuz-linux`, `initramfs-linux.img`). Reports the running
//! kernel from `/proc/sys/kernel/osrelease`, orders versions
//! numerically, and renders systemd-boot `.conf` entries for a
//! chosen kernel.

use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub enum KernelError {
    Io(std::io::Error),
    Parse(String),
}

impl fmt::Display for KernelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "io error: {e}"),
            Self::Parse(m) => write!(f, "parse error: {m}"),
        }
    }
}

impl std::error::Error for KernelError {}

impl From<std::io::Error> for KernelError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// One installed kernel image + companions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KernelImage {
    /// Short name (`linux`, `7.0.0-44-generic`, ...).
    pub name: String,
    /// Kernel release string (from modules dir or image suffix).
    pub version: String,
    /// Path to the kernel image (`vmlinuz*`).
    pub kernel_path: PathBuf,
    /// Matching initrd/initramfs image, if found.
    pub initrd_path: Option<PathBuf>,
    /// Matching `config-*` file, if found.
    pub config_path: Option<PathBuf>,
    /// Whether `/lib/modules/<version>` exists.
    pub has_modules: bool,
    /// Whether this is the currently running kernel.
    pub is_current: bool,
}

/// Extract version-ish suffix from a kernel filename.
/// `vmlinuz-7.0.0-44-generic` → `7.0.0-44-generic`;
/// `vmlinuz-linux` → `linux`; `vmlinuz` → ``.
fn suffix_of(filename: &str) -> Option<String> {
    let stem = filename.strip_prefix("vmlinuz")?;
    Some(stem.strip_prefix('-').unwrap_or("").to_string())
}

/// Find a companion file for kernel suffix `sfx` in `dir`.
fn find_companion(dir: &Path, prefixes: &[&str], sfx: &str) -> Option<PathBuf> {
    for p in dir.read_dir().ok()?.flatten() {
        let name = p.file_name();
        let Some(name) = name.to_str() else { continue };
        for prefix in prefixes {
            if let Some(rest) = name.strip_prefix(prefix) {
                // rest must be "-<sfx>" or "<sfx>" (initramfs-linux.img)
                let candidate = rest
                    .strip_prefix('-')
                    .unwrap_or(rest)
                    .trim_end_matches(".img");
                if candidate == sfx || (sfx.is_empty() && candidate.is_empty()) {
                    return Some(p.path());
                }
            }
        }
    }
    None
}

/// Numeric-ish version comparison: split on non-digits, compare
/// component-wise; longer wins on tie.
pub fn version_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let pa: Vec<u64> = a
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse().ok())
        .collect();
    let pb: Vec<u64> = b
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse().ok())
        .collect();
    for (x, y) in pa.iter().zip(pb.iter()) {
        match x.cmp(y) {
            std::cmp::Ordering::Equal => continue,
            o => return o,
        }
    }
    pa.len().cmp(&pb.len())
}

/// Scan `boot_dir` for installed kernels.
pub fn scan_boot(boot_dir: &Path) -> Result<Vec<KernelImage>, KernelError> {
    let modules_root = PathBuf::from("/lib/modules");
    let current = std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let mut kernels = Vec::new();
    for ent in boot_dir.read_dir()? {
        let ent = ent?;
        let fname = ent.file_name();
        let Some(fname) = fname.to_str() else {
            continue;
        };
        if !fname.starts_with("vmlinuz") {
            continue;
        }
        // Skip symlinks pointing nowhere is fine — still an image ref.
        let Some(sfx) = suffix_of(fname) else {
            continue;
        };
        let version = if modules_root.join(&sfx).is_dir() {
            sfx.clone()
        } else if !sfx.is_empty() {
            sfx.clone()
        } else {
            // bare vmlinuz — resolve symlink target name if possible
            std::fs::read_link(ent.path())
                .ok()
                .and_then(|t| t.file_name().map(|s| s.to_string_lossy().into_owned()))
                .and_then(|n| suffix_of(&n).filter(|s| !s.is_empty()))
                .unwrap_or_default()
        };
        let initrd = find_companion(boot_dir, &["initrd.img", "initramfs", "initrd"], &sfx);
        let config = find_companion(boot_dir, &["config-"], &sfx);
        kernels.push(KernelImage {
            name: if sfx.is_empty() {
                fname.trim_end_matches(".efi").to_string()
            } else {
                sfx.clone()
            },
            has_modules: !version.is_empty() && modules_root.join(&version).is_dir(),
            is_current: !version.is_empty() && version == current,
            version,
            kernel_path: ent.path(),
            initrd_path: initrd,
            config_path: config,
        });
    }
    // Highest version first.
    kernels.sort_by(|a, b| version_cmp(&b.version, &a.version));
    Ok(kernels)
}

/// Render a systemd-boot entry `.conf` for a kernel.
/// `linux`/`initrd` paths are relative to the boot partition root
/// (e.g. `/vmlinuz-linux`, `/initramfs-linux.img`).
pub fn render_entry(
    title: &str,
    linux_path: &str,
    initrd_path: Option<&str>,
    options: &str,
) -> String {
    let mut s = String::new();
    s.push_str(&format!("title SigmaOS ({title})\n"));
    s.push_str(&format!("linux {linux_path}\n"));
    if let Some(i) = initrd_path {
        s.push_str(&format!("initrd {i}\n"));
    }
    s.push_str(&format!("options {options}\n"));
    s
}

/// Kernel selection backend.
pub struct KernelSelection {
    boot_dir: PathBuf,
    entries_dir: PathBuf,
}

impl KernelSelection {
    pub fn new() -> Self {
        Self {
            boot_dir: std::env::var_os("SIGMAOS_BOOT_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/boot")),
            entries_dir: std::env::var_os("SIGMAOS_BOOT_ENTRIES_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/boot/loader/entries")),
        }
    }

    /// All installed kernels, newest first.
    pub fn kernels(&self) -> Result<Vec<KernelImage>, KernelError> {
        scan_boot(&self.boot_dir)
    }

    /// Currently running kernel release.
    pub fn current(&self) -> String {
        std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    }

    /// The default (newest non-current-ok) kernel — first in sorted list.
    pub fn default_kernel(&self) -> Result<Option<KernelImage>, KernelError> {
        Ok(self.kernels()?.into_iter().next())
    }

    /// Write a systemd-boot entry for `kernel` into entries_dir.
    /// `options` is the kernel command line (e.g. `root=UUID=...`).
    pub fn write_entry(
        &self,
        kernel: &KernelImage,
        options: &str,
        filename: &str,
    ) -> Result<PathBuf, KernelError> {
        // Paths in the entry are relative to the boot partition root —
        // use the file names since /boot is typically the ESP root or
        // a subdir; keep absolute-style paths matching archiso layout.
        let linux = format!(
            "/{}",
            kernel.kernel_path.file_name().unwrap().to_string_lossy()
        );
        let initrd = kernel
            .initrd_path
            .as_ref()
            .map(|p| format!("/{}", p.file_name().unwrap().to_string_lossy()));
        let conf = render_entry(&kernel.version, &linux, initrd.as_deref(), options);
        if filename.contains('/') || filename.contains("..") {
            return Err(KernelError::Parse(format!(
                "invalid entry filename {filename:?}"
            )));
        }
        std::fs::create_dir_all(&self.entries_dir)?;
        let path = self.entries_dir.join(format!("{filename}.conf"));
        std::fs::write(&path, conf)?;
        Ok(path)
    }
}

impl Default for KernelSelection {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_version_cmp() {
        assert_eq!(
            version_cmp("7.0.0-44", "6.17.0-20"),
            std::cmp::Ordering::Greater
        );
        assert_eq!(
            version_cmp("7.0.0-44", "7.0.0-43"),
            std::cmp::Ordering::Greater
        );
        assert_eq!(version_cmp("6.1", "6.1"), std::cmp::Ordering::Equal);
        assert_eq!(version_cmp("5.15", "6.1"), std::cmp::Ordering::Less);
    }

    #[test]
    fn test_scan_boot_debian_layout() {
        let dir = std::env::temp_dir().join(format!("sigmaos-kv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("vmlinuz-6.1.0-10-amd64"), b"k").unwrap();
        std::fs::write(dir.join("initrd.img-6.1.0-10-amd64"), b"i").unwrap();
        std::fs::write(dir.join("config-6.1.0-10-amd64"), b"c").unwrap();
        std::fs::write(dir.join("config-7.0.0-1-amd64"), b"c").unwrap();
        std::fs::write(dir.join("vmlinuz-7.0.0-1-amd64"), b"k").unwrap();
        std::fs::write(dir.join("initrd.img-7.0.0-1-amd64"), b"i").unwrap();
        let ks = scan_boot(&dir).unwrap();
        assert_eq!(ks.len(), 2);
        // 7.0.0 sorts first
        assert!(ks[0].version.contains("7.0.0"));
        assert!(ks[0].initrd_path.is_some());
        assert!(ks[0].config_path.is_some());
        assert!(ks[1].initrd_path.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_render_entry() {
        let conf = render_entry(
            "6.1.0-10-amd64",
            "/vmlinuz-6.1.0-10-amd64",
            Some("/initrd.img-6.1.0-10-amd64"),
            "root=UUID=abc ro quiet",
        );
        assert!(conf.contains("title SigmaOS (6.1.0-10-amd64)"));
        assert!(conf.contains("linux /vmlinuz-6.1.0-10-amd64"));
        assert!(conf.contains("initrd /initrd.img-6.1.0-10-amd64"));
        assert!(conf.contains("options root=UUID=abc ro quiet"));
    }

    #[test]
    fn test_scan_boot_arch_layout() {
        let dir = std::env::temp_dir().join(format!("sigmaos-kv2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // vmlinuz-linux is usually a symlink; write a real file for test.
        std::fs::write(dir.join("vmlinuz-linux"), b"k").unwrap();
        std::fs::write(dir.join("initramfs-linux.img"), b"i").unwrap();
        let ks = scan_boot(&dir).unwrap();
        assert_eq!(ks.len(), 1);
        assert_eq!(ks[0].name, "linux");
        assert!(ks[0].initrd_path.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
