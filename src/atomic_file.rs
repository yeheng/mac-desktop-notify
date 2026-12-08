//! 原子落盘：临时文件 + rename，并收紧权限。
//!
//! 三处都要它：设置文件、历史快照、回执文件。写成一份，免得每处各写
//! 一遍「tmp → rename」，也免得权限只有两处收紧。

use std::io::Write;
use std::path::Path;

/// 原子写一个文件。
///
/// - 先写同目录下的临时文件，再 `rename` 过去：崩溃或断电不会留下半档。
/// - 临时文件与目标文件都是 `0600`：这些文件里有通知正文、回执内容，
///   同机别的用户不该读到（Unix socket 已经是 0600，这里跟上）。
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = tmp_path(path);
    {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    tighten(&tmp)?;
    std::fs::rename(&tmp, path)?;
    // rename 保留源文件的权限位，但目录被换过之后仍显式收一次：
    // 目标路径上可能已经有别的进程写的旧文件。
    tighten(path)
}

/// 临时文件路径：与目标同名加后缀，同目录 → rename 是原子的。
pub fn tmp_path(path: &Path) -> std::path::PathBuf {
    let mut name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_owned());
    name.push_str(".tmp");
    path.with_file_name(name)
}

/// 权限收紧到 `0600`。非 Unix 平台跳过（没有权限位这回事）。
fn tighten(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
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
        assert!(!tmp_path(&path).exists(), "临时文件不能留在盘上");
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
