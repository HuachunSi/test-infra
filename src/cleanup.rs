#![allow(unsafe_code)]
//! 通过 `atexit` 实现同步容器清理。
//!
//! Rust 测试框架在测试完成后会调用 [`std::process::exit`]，这会跳过静态变量的
//! [`Drop`] 清理。但是，通过 C 运行时注册的 `atexit` 回调会被 `process::exit`
//! 调用。本模块存储 Docker 容器 ID 并在 `atexit` 处理器中清理它们。

use std::sync::{Mutex, Once};

static IDS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static HOOKED: Once = Once::new();

unsafe extern "C" {
    /// 注册一个在 `exit()` 被调用时执行的函数。
    fn atexit(cb: extern "C" fn()) -> std::ffi::c_int;
}

/// 注册一个 Docker 容器 ID，在进程退出时清理。
///
/// 首次调用时会安装 `atexit` 处理器，后续调用只追加 ID 到列表中。
pub(crate) fn register(container_id: String) {
    IDS.lock().unwrap().push(container_id);
    HOOKED.call_once(|| unsafe {
        atexit(atexit_cleanup);
    });
}

extern "C" fn atexit_cleanup() {
    if let Ok(ids) = IDS.lock() {
        for id in ids.iter() {
            let _ = std::process::Command::new("docker")
                .args(["rm", "-f", id])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .output();
        }
    }
}
