//! 原生半透明底材：Windows 11 Mica / macOS vibrancy。
//!
//! 只负责把系统材质挂到窗口底层；真正的透明画布与玻璃化外壳由绘制层
//! 依据 `State::native_backdrop` 控制。系统不支持（如 Windows 10、Linux）
//! 或接口调用失败时返回 `false`，绘制层继续使用不透明纯色兜底。
//!
//! macOS 的 `NSVisualEffectView` 自身跟随系统明暗与窗口激活态，但重刷前仍要
//! 先清掉旧的 effect view，否则主题切换多次会叠出多层模糊。

use winit::window::Window;

/// 应用原生底材；返回是否真的生效。
pub(crate) fn apply(window: &Window, dark: bool) -> bool {
    #[cfg(target_os = "windows")]
    {
        match window_vibrancy::apply_mica(window, Some(dark)) {
            Ok(()) => {
                log::info!("原生底材：Windows Mica（dark={dark}）");
                true
            }
            Err(err) => {
                log::warn!("原生底材不可用，回退纯色：{err}");
                false
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = dark;
        // crate 每次 apply 都会插入一个新的 effect view；先清掉旧的。
        let _ = window_vibrancy::clear_vibrancy(window);
        match window_vibrancy::apply_vibrancy(
            window,
            window_vibrancy::NSVisualEffectMaterial::Sidebar,
            Some(window_vibrancy::NSVisualEffectState::FollowsWindowActiveState),
            Some(12.0),
        ) {
            Ok(()) => {
                log::info!("原生底材：macOS vibrancy");
                true
            }
            Err(err) => {
                log::warn!("原生底材不可用，回退纯色：{err}");
                false
            }
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (window, dark);
        false
    }
}
