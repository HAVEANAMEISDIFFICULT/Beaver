use tracing::debug;
use windows::Win32::System::Power::{
    ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
};

/// RAII 防休眠锁：播放期间保持屏幕与系统唤醒，Drop 时恢复默认电源策略
pub struct WakeLock {
    active: bool,
}

impl WakeLock {
    pub fn acquire() -> Self {
        let prev = unsafe {
            SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED)
        };
        let active = prev.0 != 0;
        debug!("获取防休眠 WakeLock: active={active}");
        Self { active }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }
}

impl Drop for WakeLock {
    fn drop(&mut self) {
        if self.active {
            unsafe {
                let _ = SetThreadExecutionState(ES_CONTINUOUS);
            }
            debug!("释放防休眠 WakeLock");
        }
    }
}
