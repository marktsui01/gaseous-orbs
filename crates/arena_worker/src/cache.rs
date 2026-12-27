//! Bounded local LRU cache for compiled `.cwasm` artifacts produced by `--compile-only`.

use rand::RngCore;
use std::fs::{self, DirBuilder, OpenOptions, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub const DEFAULT_CWASM_CACHE_MAX_BYTES: u64 = 128 * 1024 * 1024;
const DEFAULT_CWASM_CACHE_DIR_NAME: &str = "arena_cwasm_cache";

#[derive(Debug, Clone)]
pub struct CwasmCache {
    dir: PathBuf,
    max_bytes: u64,
}

impl CwasmCache {
    pub fn from_env() -> Self {
        let dir = std::env::var_os("ARENA_CWASM_CACHE_DIR")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join(DEFAULT_CWASM_CACHE_DIR_NAME));
        let max_bytes = std::env::var("ARENA_CWASM_CACHE_MAX_BYTES")
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(DEFAULT_CWASM_CACHE_MAX_BYTES);
        Self::new(dir, max_bytes)
    }

    pub fn new(dir: PathBuf, max_bytes: u64) -> Self {
        Self { dir, max_bytes }
    }

    pub fn is_enabled(&self) -> bool {
        self.max_bytes > 0
    }

    fn ensure_private_dir(&self) -> Result<(), String> {
        if let Some(parent) = self.dir.parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("create cwasm cache parent: {}", e))?;
            }
        }
        match DirBuilder::new().mode(0o700).create(&self.dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("create cwasm cache dir: {}", e)),
        }
        let meta = fs::symlink_metadata(&self.dir)
            .map_err(|e| format!("stat cwasm cache dir: {}", e))?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err("cwasm cache path is not a real directory".to_string());
        }
        let euid = unsafe { libc::geteuid() };
        if meta.uid() != euid {
            return Err(format!(
                "cwasm cache dir owned by uid {} (expected {})",
                meta.uid(),
                euid
            ));
        }
        if (meta.mode() & 0o077) != 0 {
            fs::set_permissions(&self.dir, Permissions::from_mode(0o700))
                .map_err(|e| format!("chmod cwasm cache dir: {}", e))?;
        }
        Ok(())
    }

    fn entry_path(&self, wasm_sha256: &str, engine_fp: &str) -> Option<PathBuf> {
        if wasm_sha256.len() != 64 || !wasm_sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        if engine_fp.is_empty()
            || engine_fp.len() > 64
            || !engine_fp.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return None;
        }
        Some(
            self.dir
                .join(format!("{}_{}.cwasm", wasm_sha256.to_ascii_lowercase(), engine_fp)),
        )
    }

    pub fn get(&self, wasm_sha256: &str, engine_fp: &str, max_file_bytes: usize) -> Option<PathBuf> {
        if !self.is_enabled() {
            return None;
        }
        if self.ensure_private_dir().is_err() {
            return None;
        }
        let path = self.entry_path(wasm_sha256, engine_fp)?;
        let meta = fs::symlink_metadata(&path).ok()?;
        let euid = unsafe { libc::geteuid() };
        if meta.file_type().is_symlink()
            || !meta.is_file()
            || meta.uid() != euid
            || meta.len() > max_file_bytes as u64
        {
            return None;
        }
        if let Ok(file) = OpenOptions::new().write(true).open(&path) {
            let _ = file.set_modified(SystemTime::now());
        }
        Some(path)
    }

    pub fn put_from_file(
        &self,
        wasm_sha256: &str,
        engine_fp: &str,
        src_cwasm: &Path,
    ) -> Result<PathBuf, String> {
        if !self.is_enabled() {
            return Err("cwasm cache disabled".to_string());
        }
        self.ensure_private_dir()?;
        let final_path = self
            .entry_path(wasm_sha256, engine_fp)
            .ok_or_else(|| "invalid cwasm cache key".to_string())?;

        let mut src = fs::File::open(src_cwasm)
            .map_err(|e| format!("open compiled cwasm for cache: {}", e))?;
        let mut tmp_path = None;
        let mut tmp_file = None;
        for _ in 0..8 {
            let mut nonce = [0u8; 8];
            rand::rngs::OsRng.fill_bytes(&mut nonce);
            let candidate = self.dir.join(format!(
                ".tmp_{}_{:016x}",
                std::process::id(),
                u64::from_le_bytes(nonce)
            ));
            match OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&candidate)
            {
                Ok(f) => {
                    tmp_path = Some(candidate);
                    tmp_file = Some(f);
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("create cwasm cache tmp file: {}", e)),
            }
        }
        let tmp_path = tmp_path.ok_or_else(|| "failed to allocate cache tmp file".to_string())?;
        let mut tmp_file = tmp_file.expect("tmp file opened");

        if let Err(e) = io::copy(&mut src, &mut tmp_file).and_then(|_| io::Write::flush(&mut tmp_file)) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("write cwasm cache tmp file: {}", e));
        }
        drop(tmp_file);
        if let Err(e) = fs::rename(&tmp_path, &final_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("commit cwasm cache entry: {}", e));
        }
        self.evict_lru(&final_path);
        Ok(final_path)
    }

    pub fn invalidate(&self, wasm_sha256: &str, engine_fp: &str) {
        if let Some(path) = self.entry_path(wasm_sha256, engine_fp) {
            let _ = fs::remove_file(path);
        }
    }

    fn evict_lru(&self, keep_path: &Path) {
        let Ok(rd) = fs::read_dir(&self.dir) else {
            return;
        };
        let mut entries: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
        let mut total_bytes = 0u64;
        for item in rd.flatten() {
            let path = item.path();
            if path.extension().and_then(|e| e.to_str()) != Some("cwasm") {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() || !meta.is_file() {
                continue;
            }
            let len = meta.len();
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            total_bytes = total_bytes.saturating_add(len);
            entries.push((path, len, modified));
        }
        if total_bytes <= self.max_bytes {
            return;
        }
        entries.sort_by_key(|(_, _, modified)| *modified);
        for (path, len, _) in entries {
            if total_bytes <= self.max_bytes {
                break;
            }
            if path == keep_path {
                continue;
            }
            if fs::remove_file(&path).is_ok() {
                total_bytes = total_bytes.saturating_sub(len);
            }
        }
    }
}
