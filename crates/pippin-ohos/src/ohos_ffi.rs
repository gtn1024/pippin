//! Minimal, exact FFI bindings for OpenHarmony NDK APIs used by pippin-ohos
//! (NAPI, XComponent, HiLog).

#![allow(non_camel_case_types, non_snake_case, dead_code)]

use std::ffi::{c_char, c_int, c_uint, c_void};

pub type napi_env = *mut c_void;
pub type napi_value = *mut c_void;
pub type napi_callback_info = *mut c_void;
pub type napi_status = i32;

pub const NAPI_OK: napi_status = 0;
pub const NAPI_AUTO_LENGTH: usize = usize::MAX;
pub const NAPI_DEFAULT_METHOD: u32 = (1 << 0) | (1 << 2);
pub const NAPI_MODULE_VERSION: c_int = 1;

pub type napi_callback =
    Option<unsafe extern "C" fn(env: napi_env, info: napi_callback_info) -> napi_value>;
pub type napi_addon_register_func =
    Option<unsafe extern "C" fn(env: napi_env, exports: napi_value) -> napi_value>;

#[repr(C)]
pub struct napi_property_descriptor {
    pub utf8name: *const c_char,
    pub name: napi_value,
    pub method: napi_callback,
    pub getter: napi_callback,
    pub setter: napi_callback,
    pub value: napi_value,
    pub attributes: u32,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct napi_module {
    pub nm_version: c_int,
    pub nm_flags: c_uint,
    pub nm_filename: *const c_char,
    pub nm_register_func: napi_addon_register_func,
    pub nm_modname: *const c_char,
    pub nm_priv: *mut c_void,
    pub reserved: [*mut c_void; 4],
}

unsafe impl Sync for napi_module {}

#[link(name = "ace_napi.z")]
unsafe extern "C" {
    pub fn napi_module_register(mod_: *mut napi_module);
    pub fn napi_define_properties(
        env: napi_env,
        object: napi_value,
        property_count: usize,
        properties: *const napi_property_descriptor,
    ) -> napi_status;
    pub fn napi_get_named_property(
        env: napi_env,
        object: napi_value,
        utf8name: *const c_char,
        result: *mut napi_value,
    ) -> napi_status;
    pub fn napi_unwrap(env: napi_env, js_object: napi_value, result: *mut *mut c_void)
        -> napi_status;
    pub fn napi_get_cb_info(
        env: napi_env,
        cbinfo: napi_callback_info,
        argc: *mut usize,
        argv: *mut napi_value,
        this_arg: *mut napi_value,
        data: *mut *mut c_void,
    ) -> napi_status;
    pub fn napi_get_value_string_utf8(
        env: napi_env,
        value: napi_value,
        buf: *mut c_char,
        bufsize: usize,
        result: *mut usize,
    ) -> napi_status;
    pub fn napi_get_value_int32(
        env: napi_env,
        value: napi_value,
        result: *mut i32,
    ) -> napi_status;
    pub fn napi_get_value_double(
        env: napi_env,
        value: napi_value,
        result: *mut f64,
    ) -> napi_status;
    pub fn napi_get_value_bool(
        env: napi_env,
        value: napi_value,
        result: *mut bool,
    ) -> napi_status;
    pub fn napi_create_string_utf8(
        env: napi_env,
        str_: *const c_char,
        length: usize,
        result: *mut napi_value,
    ) -> napi_status;
    pub fn napi_create_int32(
        env: napi_env,
        value: i32,
        result: *mut napi_value,
    ) -> napi_status;
    pub fn napi_get_boolean(
        env: napi_env,
        value: bool,
        result: *mut napi_value,
    ) -> napi_status;
    pub fn napi_get_undefined(env: napi_env, result: *mut napi_value) -> napi_status;
    pub fn napi_get_arraybuffer_info(
        env: napi_env,
        arraybuffer: napi_value,
        data: *mut *mut c_void,
        byte_length: *mut usize,
    ) -> napi_status;
}

// --- XComponent ---

pub type OH_NativeXComponent = c_void;

pub const OH_NATIVEXCOMPONENT_RESULT_SUCCESS: i32 = 0;

#[repr(C)]
pub struct OH_NativeXComponent_Callback {
    pub OnSurfaceCreated: Option<unsafe extern "C" fn(component: *mut OH_NativeXComponent, window: *mut c_void)>,
    pub OnSurfaceChanged: Option<unsafe extern "C" fn(component: *mut OH_NativeXComponent, window: *mut c_void)>,
    pub OnSurfaceDestroyed: Option<unsafe extern "C" fn(component: *mut OH_NativeXComponent, window: *mut c_void)>,
    pub DispatchTouchEvent: Option<unsafe extern "C" fn(component: *mut OH_NativeXComponent, window: *mut c_void)>,
}

#[link(name = "ace_ndk.z")]
unsafe extern "C" {
    pub fn OH_NativeXComponent_RegisterCallback(
        component: *mut OH_NativeXComponent,
        callback: *mut OH_NativeXComponent_Callback,
    ) -> i32;
    pub fn OH_NativeXComponent_GetXComponentSize(
        component: *mut OH_NativeXComponent,
        window: *const c_void,
        width: *mut u64,
        height: *mut u64,
    ) -> i32;
}

// --- HiLog ---

pub const LOG_APP: c_int = 0;
pub const LOG_DEBUG: c_int = 3;
pub const LOG_INFO: c_int = 4;
pub const LOG_WARN: c_int = 5;
pub const LOG_ERROR: c_int = 6;

#[link(name = "hilog_ndk.z")]
unsafe extern "C" {
    pub fn OH_LOG_Print(
        log_type: c_int,
        level: c_int,
        domain: c_uint,
        tag: *const c_char,
        fmt: *const c_char,
        ...
    ) -> c_int;
}
