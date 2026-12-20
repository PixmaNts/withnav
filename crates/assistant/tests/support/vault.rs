//! Shared by tests that store secrets through the encrypted vault: a 32-byte test key, its
//! private file and the in-process key-path override for one home. Never a real key.

#![allow(dead_code)]

use std::path::Path;

/// Writes `byte` repeated 32 times as the vault key at `path` (mode 0600, parent 0700) and
/// points the in-process vault of `config_dir` at it.
pub fn install_key(config_dir: &Path, key_path: &Path, byte: u8) {
    write_key(key_path, byte);
    assistant::vault::set_key_file_for(config_dir, Some(key_path));
}

/// Writes a 32-byte key file at `path` with mode 0600, creating its parent 0700.
pub fn write_key(path: &Path, byte: u8) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
    }
    std::fs::write(path, [byte; assistant::vault::KEY_BYTES]).unwrap();
    set_mode(path, 0o600);
}

#[cfg(unix)]
pub fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[cfg(not(unix))]
pub fn set_mode(_path: &Path, _mode: u32) {}

/// Stores one named secret through the vault of `config_dir`.
pub fn store_secret(config_dir: &Path, name: &str, value: &str) {
    assistant::secrets::set(config_dir, name, value).unwrap();
}
