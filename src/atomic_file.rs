//! 原子落盘：临时文件 + rename，并收紧权限。
//!
//! 三处都要它：设置文件、历史快照、回执文件。写成一份，免得每处各写
//! 一遍「tmp → rename」，也免得权限只有两处收紧。

use std::io::Write;
use std::path::Path;

/// 原子写一个文件。
///
/// - 先写同目录下的临时文件，再 `rename` 过去：崩溃或断电不会留下半档。
/// - Unix 使用 0600，Windows 在创建时仅授权当前用户和 SYSTEM。
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = tmp_path(path);
    #[cfg(windows)]
    let mut file = crate::win::private_file(&tmp)?;
    #[cfg(unix)]
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let result = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = result.and_then(|_| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    result
}

pub fn tmp_path(path: &Path) -> std::path::PathBuf {
    path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_atomically_and_leaves_no_temp_file() {
        let dir = std::env::temp_dir().join(format!("nc-atomic-{}", uuid::Uuid::new_v4()));
        let path = dir.join("history.json");
        write_atomic(&path, b"{\"a\":1}").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"{\"a\":1}");
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            1,
            "临时文件不能留在盘上"
        );
        // 覆盖一次：旧内容不能残留。
        write_atomic(&path, b"{\"a\":2}").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"{\"a\":2}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("nc-atomic-{}", uuid::Uuid::new_v4()));
        let path = dir.join("history.json");
        write_atomic(&path, b"{}").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "落盘文件必须是 0600");
        std::fs::remove_dir_all(dir).ok();
    }
}
