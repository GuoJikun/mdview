//! 文件系统基础设施：原子写、文本文件读写（保留编码与行尾）与文件指纹。
//!
//! 桌面端、应用层 `StdFileStore` 与配置持久化共用这一套实现，避免各写一份
//! 原子替换或编码判定逻辑后行为漂移。

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use crate::text::{self, TextEncoding};

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// 读入的文本文件：正文已把换行规范化为 `\n`，同时记住原编码与是否使用 CRLF。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextFile {
    pub text: String,
    pub encoding: TextEncoding,
    pub crlf: bool,
}

fn tmp_path(path: &Path) -> PathBuf {
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    path.with_extension(format!("mdview-{}-{seq}.tmp", std::process::id()))
}

/// 把临时文件原子替换到目标路径。目标不存在时创建，存在时原子覆盖。
pub fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let tmp = tmp_path(path);
    let mut file = File::create(&tmp)?;
    if let Err(err) = file.write_all(bytes).and_then(|_| file.sync_all()) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    drop(file);
    if let Err(err) = atomic_replace(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

/// 读取文本文件：UTF-8（含 BOM）优先，失败回落 GB18030；正文换行统一成 `\n`。
pub fn read_text_file(path: &Path) -> io::Result<TextFile> {
    let bytes = fs::read(path)?;
    let (text, encoding) = text::decode(&bytes);
    let crlf = text.contains("\r\n");
    let text = if text.contains('\r') {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text
    };
    Ok(TextFile {
        text,
        encoding,
        crlf,
    })
}

/// 按原编码与原行尾写回文本文件（同目录临时文件 + 原子替换）。
pub fn write_text_file(
    path: &Path,
    text: &str,
    encoding: TextEncoding,
    crlf: bool,
) -> io::Result<()> {
    let payload = if crlf {
        text.replace('\n', "\r\n")
    } else {
        text.to_string()
    };
    atomic_write(path, &text::encode(&payload, encoding))
}

/// 磁盘指纹：mtime 纳秒 + 文件长度，用来发现外部修改并挡掉自己保存触发的事件。
pub fn fingerprint(path: &Path) -> Option<(u128, u64)> {
    let md = fs::metadata(path).ok()?;
    let mtime = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some((mtime, md.len()))
}

#[cfg(windows)]
fn atomic_replace(tmp: &Path, target: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        #[link_name = "MoveFileExW"]
        fn move_file_ex_w(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }

    let from: Vec<u16> = tmp.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: 两个指针都指向以 NUL 结尾、调用期间有效的 UTF-16 缓冲区；
    // flags 是有效常量组合。MOVEFILE_REPLACE_EXISTING 让内核原子覆盖目标。
    let ok = unsafe {
        move_file_ex_w(
            from.as_ptr(),
            to.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn atomic_replace(tmp: &Path, target: &Path) -> io::Result<()> {
    // POSIX rename 语义：目标存在时原子替换，不存在时原子创建。
    fs::rename(tmp, target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("mdview-fs-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn crlf_and_encoding_round_trip() {
        let dir = temp_dir("crlf");
        let path = dir.join("gbk.txt");
        let bytes = [0xC4, 0xE3, 0xBA, 0xC3, b'\r', b'\n'];
        fs::write(&path, bytes).unwrap();
        let file = read_text_file(&path).unwrap();
        assert_eq!(file.encoding, TextEncoding::Gb18030);
        assert!(file.crlf);
        assert_eq!(file.text, "你好\n");
        write_text_file(&path, "第二行\n", file.encoding, true).unwrap();
        let round = read_text_file(&path).unwrap();
        assert_eq!(round.text, "第二行\n");
        // 编码写回仍是 GB18030，且行尾恢复为 CRLF。
        assert_eq!(
            fs::read(&path).unwrap(),
            [0xB5, 0xDA, 0xB6, 0xFE, 0xD0, 0xD0, b'\r', b'\n']
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn atomic_write_replaces_existing_and_leaves_no_tmp() {
        let dir = temp_dir("atomic");
        let path = dir.join("a.txt");
        atomic_write(&path, b"old").unwrap();
        atomic_write(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name != "a.txt")
            .collect();
        assert!(leftovers.is_empty(), "遗留临时文件：{leftovers:?}");
        fs::remove_dir_all(&dir).ok();
    }
}
