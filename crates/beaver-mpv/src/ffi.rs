use std::ffi::{CStr, CString, c_char, c_double, c_int, c_void};
use std::path::Path;
use std::sync::Arc;

use libloading::Library;
use thiserror::Error;

/// libmpv 句柄不透明指针
pub enum MpvHandle {}

// libmpv 格式常量
pub const MPV_FORMAT_NONE: c_int = 0;
pub const MPV_FORMAT_STRING: c_int = 1;
pub const MPV_FORMAT_OSD_STRING: c_int = 2;
pub const MPV_FORMAT_FLAG: c_int = 3;
pub const MPV_FORMAT_INT64: c_int = 4;
pub const MPV_FORMAT_DOUBLE: c_int = 5;

// libmpv 核心事件 ID
pub const MPV_EVENT_NONE: c_int = 0;
pub const MPV_EVENT_SHUTDOWN: c_int = 1;
pub const MPV_EVENT_START_FILE: c_int = 6;
pub const MPV_EVENT_END_FILE: c_int = 7;
pub const MPV_EVENT_FILE_LOADED: c_int = 8;
pub const MPV_EVENT_SEEK: c_int = 20;
pub const MPV_EVENT_PLAYBACK_RESTART: c_int = 21;
pub const MPV_EVENT_PROPERTY_CHANGE: c_int = 22;

#[repr(C)]
pub struct MpvEvent {
    pub event_id: c_int,
    pub error: c_int,
    pub reply_userdata: u64,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct MpvEventProperty {
    pub name: *const c_char,
    pub format: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct MpvEventEndFile {
    pub reason: c_int,
    pub error: c_int,
    pub playlist_entry_id: i64,
    pub playlist_insert_id: i64,
    pub playlist_insert_num_entries: c_int,
}

#[derive(Debug, Error)]
pub enum MpvError {
    #[error("加载 libmpv 动态库失败: {0}")]
    LoadLibrary(String),
    #[error("mpv_create 返回空指针")]
    CreateFailed,
    #[error("libmpv 调用失败 (code={code}): {message}")]
    Api { code: c_int, message: String },
    #[error("字符串包含空字节: {0}")]
    NulByte(#[from] std::ffi::NulError),
    #[error("未找到 libmpv-2.dll，已搜索 exe 同目录、runtime/ 与系统 PATH")]
    DllNotFound,
}

type FnClientApiVersion = unsafe extern "C" fn() -> u64;
type FnCreate = unsafe extern "C" fn() -> *mut MpvHandle;
type FnInitialize = unsafe extern "C" fn(*mut MpvHandle) -> c_int;
type FnTerminateDestroy = unsafe extern "C" fn(*mut MpvHandle);
type FnSetOption = unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int;
type FnSetOptionString = unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int;
type FnSetProperty =
    unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int;
type FnSetPropertyString =
    unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int;
type FnGetProperty =
    unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int;
type FnGetPropertyString = unsafe extern "C" fn(*mut MpvHandle, *const c_char) -> *mut c_char;
type FnFree = unsafe extern "C" fn(*mut c_void);
type FnCommand = unsafe extern "C" fn(*mut MpvHandle, *const *const c_char) -> c_int;
type FnCommandString = unsafe extern "C" fn(*mut MpvHandle, *const c_char) -> c_int;
type FnObserveProperty =
    unsafe extern "C" fn(*mut MpvHandle, u64, *const c_char, c_int) -> c_int;
type FnWaitEvent = unsafe extern "C" fn(*mut MpvHandle, c_double) -> *mut MpvEvent;
type FnWakeup = unsafe extern "C" fn(*mut MpvHandle);
type FnErrorString = unsafe extern "C" fn(c_int) -> *const c_char;

/// 动态加载后的 `libmpv-2.dll` 符号表（可安全跨线程共享）
pub struct LibMpv {
    _lib: Library,
    pub client_api_version: FnClientApiVersion,
    pub create: FnCreate,
    pub initialize: FnInitialize,
    pub terminate_destroy: FnTerminateDestroy,
    pub set_option: FnSetOption,
    pub set_option_string: FnSetOptionString,
    pub set_property: FnSetProperty,
    pub set_property_string: FnSetPropertyString,
    pub get_property: FnGetProperty,
    pub get_property_string: FnGetPropertyString,
    pub free: FnFree,
    pub command: FnCommand,
    pub command_string: FnCommandString,
    pub observe_property: FnObserveProperty,
    pub wait_event: FnWaitEvent,
    pub wakeup: FnWakeup,
    pub error_string: FnErrorString,
}

// Library 函数指针在 libmpv 生命周期内只读且线程安全
unsafe impl Send for LibMpv {}
unsafe impl Sync for LibMpv {}

impl LibMpv {
    pub fn load_from_path(path: &Path) -> Result<Arc<Self>, MpvError> {
        // Safety: 加载标准 libmpv-2.dll 并解析官方 C-API 导出符号
        unsafe {
            let lib = Library::new(path)
                .map_err(|e| MpvError::LoadLibrary(format!("{}: {e}", path.display())))?;

            macro_rules! load_sym {
                ($name:literal, $ty:ty) => {
                    *lib.get::<$ty>($name)
                        .map_err(|e| MpvError::LoadLibrary(format!("缺少符号 {}: {e}", String::from_utf8_lossy($name))))?
                };
            }

            let client_api_version = load_sym!(b"mpv_client_api_version\0", FnClientApiVersion);
            let create = load_sym!(b"mpv_create\0", FnCreate);
            let initialize = load_sym!(b"mpv_initialize\0", FnInitialize);
            let terminate_destroy = load_sym!(b"mpv_terminate_destroy\0", FnTerminateDestroy);
            let set_option = load_sym!(b"mpv_set_option\0", FnSetOption);
            let set_option_string = load_sym!(b"mpv_set_option_string\0", FnSetOptionString);
            let set_property = load_sym!(b"mpv_set_property\0", FnSetProperty);
            let set_property_string =
                load_sym!(b"mpv_set_property_string\0", FnSetPropertyString);
            let get_property = load_sym!(b"mpv_get_property\0", FnGetProperty);
            let get_property_string =
                load_sym!(b"mpv_get_property_string\0", FnGetPropertyString);
            let free = load_sym!(b"mpv_free\0", FnFree);
            let command = load_sym!(b"mpv_command\0", FnCommand);
            let command_string = load_sym!(b"mpv_command_string\0", FnCommandString);
            let observe_property = load_sym!(b"mpv_observe_property\0", FnObserveProperty);
            let wait_event = load_sym!(b"mpv_wait_event\0", FnWaitEvent);
            let wakeup = load_sym!(b"mpv_wakeup\0", FnWakeup);
            let error_string = load_sym!(b"mpv_error_string\0", FnErrorString);

            Ok(Arc::new(Self {
                _lib: lib,
                client_api_version,
                create,
                initialize,
                terminate_destroy,
                set_option,
                set_option_string,
                set_property,
                set_property_string,
                get_property,
                get_property_string,
                free,
                command,
                command_string,
                observe_property,
                wait_event,
                wakeup,
                error_string,
            }))
        }
    }

    pub fn load_by_name(name: &str) -> Result<Arc<Self>, MpvError> {
        Self::load_from_path(Path::new(name))
    }

    pub fn api_version(&self) -> u64 {
        unsafe { (self.client_api_version)() }
    }

    pub fn check(&self, code: c_int) -> Result<(), MpvError> {
        if code >= 0 {
            return Ok(());
        }
        let message = unsafe {
            let ptr = (self.error_string)(code);
            if ptr.is_null() {
                "unknown error".to_string()
            } else {
                CStr::from_ptr(ptr).to_string_lossy().into_owned()
            }
        };
        Err(MpvError::Api { code, message })
    }

    pub(crate) fn set_opt_str(&self, handle: *mut MpvHandle, name: &str, value: &str) -> Result<(), MpvError> {
        let k = CString::new(name)?;
        let v = CString::new(value)?;
        let rc = unsafe { (self.set_option_string)(handle, k.as_ptr(), v.as_ptr()) };
        self.check(rc)
    }

    pub(crate) fn set_opt_i64(&self, handle: *mut MpvHandle, name: &str, value: i64) -> Result<(), MpvError> {
        let k = CString::new(name)?;
        let mut v = value;
        let rc = unsafe {
            (self.set_option)(
                handle,
                k.as_ptr(),
                MPV_FORMAT_INT64,
                (&mut v as *mut i64).cast::<c_void>(),
            )
        };
        self.check(rc)
    }
}
