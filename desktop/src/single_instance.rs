//! 单实例：跨进程文件锁 + 本地请求目录（纯 std，无平台 API）。
//!
//! 主实例持有 `instance.lock` 的进程级文件锁；锁在进程退出或崩溃时由系统
//! 自动释放，不依赖清理过期 PID 文件。后启动的进程拿不到锁，就把「打开文件」
//! 或「聚焦窗口」请求写成 `instance-requests/*.req` 后退出，由主实例在事件
//! 循环里轮询取走。请求文件用「临时文件 + rename」发布，读取方不会看到半截内容。

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static REQUEST_SEQ: AtomicU64 = AtomicU64::new(1);

/// 主实例句柄：持有锁文件句柄，drop 时释放锁并清理请求目录。
pub struct Primary {
    _lock: File,
    requests: PathBuf,
}

impl Drop for Primary {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.requests);
    }
}

fn lock_path(dir: &Path) -> PathBuf {
    dir.join("instance.lock")
}

fn requests_dir(dir: &Path) -> PathBuf {
    dir.join("instance-requests")
}

/// 尝试成为主实例。
///
/// `Ok(Some(primary))` 表示拿到锁并已清理上次运行留下的请求；
/// `Ok(None)` 表示已有实例在运行，调用方应转发请求后退出。
pub fn acquire(dir: &Path) -> io::Result<Option<Primary>> {
    fs::create_dir_all(dir)?;
    let lock = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(lock_path(dir))?;
    match lock.try_lock() {
        Ok(()) => {
            let requests = requests_dir(dir);
            // 上一次运行可能留下未处理的请求；新实例不能把它们再打开一遍。
            let _ = fs::remove_dir_all(&requests);
            fs::create_dir_all(&requests)?;
            Ok(Some(Primary {
                _lock: lock,
                requests,
            }))
        }
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(err)) => Err(err),
    }
}

/// 向已在运行的主实例投递请求：`Some(path)` 打开文件（新窗口），`None` 聚焦已有窗口。
pub fn send_request(dir: &Path, path: Option<&Path>) -> io::Result<()> {
    let requests = requests_dir(dir);
    fs::create_dir_all(&requests)?;
    // 主实例拿到锁后会先删除旧请求目录再重建。刚探测到锁被占用时稍等片刻，
    // 避开这段清理窗口，避免请求写进去就被删掉。
    std::thread::sleep(Duration::from_millis(40));
    fs::create_dir_all(&requests)?;

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = REQUEST_SEQ.fetch_add(1, Ordering::Relaxed);
    let name = format!("{nanos:020}-{}-{seq}.req", std::process::id());
    let final_path = requests.join(&name);
    let tmp_path = requests.join(format!("{name}.tmp"));

    let body = path
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    fs::write(&tmp_path, body.as_bytes())?;
    if let Err(err) = fs::rename(&tmp_path, &final_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

/// 取走并删除所有待处理请求（按投递顺序）。
pub fn take_requests(dir: &Path) -> Vec<Option<PathBuf>> {
    let requests = requests_dir(dir);
    let Ok(entries) = fs::read_dir(&requests) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("req"))
        .collect();
    files.sort();
    let mut out = Vec::new();
    for file in files {
        let Ok(body) = fs::read_to_string(&file) else {
            continue;
        };
        let _ = fs::remove_file(&file);
        let body = body.trim_end_matches(['\r', '\n']);
        if body.is_empty() {
            out.push(None);
        } else {
            out.push(Some(PathBuf::from(body)));
        }
    }
    out
}
