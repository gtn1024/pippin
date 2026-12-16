//! HarmonyOS PC NAPI / XComponent native module for pippin.

mod hilog;
mod keymap;
mod ohos_ffi;
mod render;
mod state;

use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr;

use pippin_core::proto::handshake::SessionMode;

use crate::ohos_ffi::{
    NAPI_AUTO_LENGTH, NAPI_DEFAULT_METHOD, NAPI_MODULE_VERSION, NAPI_OK,
    OH_NATIVEXCOMPONENT_RESULT_SUCCESS, OH_NativeXComponent, OH_NativeXComponent_Callback,
    OH_NativeXComponent_GetXComponentSize, OH_NativeXComponent_RegisterCallback, napi_callback_info,
    napi_create_string_utf8, napi_define_properties, napi_env, napi_get_arraybuffer_info,
    napi_get_boolean, napi_get_cb_info, napi_get_named_property, napi_get_undefined,
    napi_get_value_bool, napi_get_value_double, napi_get_value_int32, napi_get_value_string_utf8,
    napi_module, napi_module_register, napi_property_descriptor, napi_unwrap, napi_value,
};

static mut XCOMPONENT_CB: OH_NativeXComponent_Callback = OH_NativeXComponent_Callback {
    OnSurfaceCreated: Some(on_surface_created),
    OnSurfaceChanged: Some(on_surface_changed),
    OnSurfaceDestroyed: Some(on_surface_destroyed),
    DispatchTouchEvent: Some(on_dispatch_touch),
};

unsafe extern "C" fn on_surface_created(
    component: *mut OH_NativeXComponent,
    window: *mut c_void,
) {
    let mut w = 0u64;
    let mut h = 0u64;
    let rc = unsafe { OH_NativeXComponent_GetXComponentSize(component, window, &mut w, &mut h) };
    if rc == OH_NATIVEXCOMPONENT_RESULT_SUCCESS {
        tracing::info!("XComponent surface created: {w}x{h}");
        state::app().on_surface_created(window as usize, w as u32, h as u32);
    } else {
        tracing::warn!("GetXComponentSize failed on create: {rc}");
        state::app().on_surface_created(window as usize, 1280, 720);
    }
}

unsafe extern "C" fn on_surface_changed(
    component: *mut OH_NativeXComponent,
    window: *mut c_void,
) {
    let mut w = 0u64;
    let mut h = 0u64;
    let rc = unsafe { OH_NativeXComponent_GetXComponentSize(component, window, &mut w, &mut h) };
    if rc == OH_NATIVEXCOMPONENT_RESULT_SUCCESS {
        tracing::debug!("XComponent surface changed: {w}x{h}");
        state::app().on_surface_changed(w as u32, h as u32);
    }
}

unsafe extern "C" fn on_surface_destroyed(
    _component: *mut OH_NativeXComponent,
    _window: *mut c_void,
) {
    tracing::info!("XComponent surface destroyed");
    state::app().on_surface_destroyed();
}

unsafe extern "C" fn on_dispatch_touch(
    _component: *mut OH_NativeXComponent,
    _window: *mut c_void,
) {
}

fn undefined(env: napi_env) -> napi_value {
    let mut out = ptr::null_mut();
    unsafe { napi_get_undefined(env, &mut out) };
    out
}

fn ret_bool(env: napi_env, val: bool) -> napi_value {
    let mut out = ptr::null_mut();
    unsafe { napi_get_boolean(env, val, &mut out) };
    out
}

fn ret_string(env: napi_env, s: &str) -> napi_value {
    let mut out = ptr::null_mut();
    if let Ok(c) = CString::new(s) {
        unsafe { napi_create_string_utf8(env, c.as_ptr(), s.len(), &mut out) };
    } else {
        unsafe { napi_create_string_utf8(env, c"".as_ptr(), 0, &mut out) };
    }
    out
}

unsafe fn get_args<const N: usize>(env: napi_env, info: napi_callback_info) -> Option<[napi_value; N]> {
    let mut argc = N;
    let mut argv = [ptr::null_mut(); N];
    let st = unsafe { napi_get_cb_info(env, info, &mut argc, argv.as_mut_ptr(), ptr::null_mut(), ptr::null_mut()) };
    if st != NAPI_OK || argc < N {
        return None;
    }
    Some(argv)
}

unsafe fn arg_string(env: napi_env, val: napi_value) -> String {
    let mut len = 0usize;
    if unsafe { napi_get_value_string_utf8(env, val, ptr::null_mut(), 0, &mut len) } != NAPI_OK {
        return String::new();
    }
    let mut buf = vec![0u8; len + 1];
    let mut copied = 0usize;
    if unsafe {
        napi_get_value_string_utf8(
            env,
            val,
            buf.as_mut_ptr().cast::<c_char>(),
            buf.len(),
            &mut copied,
        )
    } != NAPI_OK
    {
        return String::new();
    }
    buf.truncate(copied);
    String::from_utf8_lossy(&buf).into_owned()
}

unsafe fn arg_i32(env: napi_env, val: napi_value) -> i32 {
    let mut out = 0i32;
    unsafe { napi_get_value_int32(env, val, &mut out) };
    out
}

unsafe fn arg_f64(env: napi_env, val: napi_value) -> f64 {
    let mut out = 0.0f64;
    unsafe { napi_get_value_double(env, val, &mut out) };
    out
}

unsafe fn arg_bool(env: napi_env, val: napi_value) -> bool {
    let mut out = false;
    unsafe { napi_get_value_bool(env, val, &mut out) };
    out
}

unsafe extern "C" fn js_connect(env: napi_env, info: napi_callback_info) -> napi_value {
    let Some(args) = (unsafe { get_args::<9>(env, info) }) else {
        return ret_bool(env, false);
    };
    let host = unsafe { arg_string(env, args[0]) };
    let user = unsafe { arg_string(env, args[1]) };
    let password = unsafe { arg_string(env, args[2]) };
    let port = unsafe { arg_i32(env, args[3]) }.clamp(1, 65535) as u16;
    let mode_str = unsafe { arg_string(env, args[4]) };
    let session_mode = if mode_str == "alt" {
        SessionMode::Alt
    } else {
        SessionMode::Share
    };
    let render_scale = unsafe { arg_f64(env, args[5]) };
    let auto_resize = unsafe { arg_bool(env, args[6]) };
    let swap_ctrl_cmd = unsafe { arg_bool(env, args[7]) };
    let density = unsafe { arg_f64(env, args[8]) };

    let ok = state::app().connect(
        host,
        user,
        password,
        port,
        session_mode,
        render_scale,
        auto_resize,
        swap_ctrl_cmd,
        density,
    );
    ret_bool(env, ok)
}

unsafe extern "C" fn js_disconnect(env: napi_env, _info: napi_callback_info) -> napi_value {
    state::app().disconnect();
    undefined(env)
}

unsafe extern "C" fn js_restart(env: napi_env, _info: napi_callback_info) -> napi_value {
    ret_bool(env, state::app().restart())
}

unsafe extern "C" fn js_set_render_scale(env: napi_env, info: napi_callback_info) -> napi_value {
    if let Some([scale]) = unsafe { get_args::<1>(env, info) } {
        state::app().set_render_scale(unsafe { arg_f64(env, scale) });
    }
    undefined(env)
}

unsafe extern "C" fn js_set_density(env: napi_env, info: napi_callback_info) -> napi_value {
    if let Some([density]) = unsafe { get_args::<1>(env, info) } {
        state::app().set_density(unsafe { arg_f64(env, density) });
    }
    undefined(env)
}

unsafe extern "C" fn js_on_pointer(env: napi_env, info: napi_callback_info) -> napi_value {
    if let Some(args) = unsafe { get_args::<4>(env, info) } {
        let action = unsafe { arg_i32(env, args[0]) };
        let button = unsafe { arg_i32(env, args[1]) };
        let nx = unsafe { arg_f64(env, args[2]) };
        let ny = unsafe { arg_f64(env, args[3]) };
        state::app().on_pointer(action, button, nx, ny);
    }
    undefined(env)
}

unsafe extern "C" fn js_on_scroll(env: napi_env, info: napi_callback_info) -> napi_value {
    if let Some(args) = unsafe { get_args::<3>(env, info) } {
        let delta_y = unsafe { arg_f64(env, args[0]) };
        let nx = unsafe { arg_f64(env, args[1]) };
        let ny = unsafe { arg_f64(env, args[2]) };
        state::app().on_scroll(delta_y, nx, ny);
    }
    undefined(env)
}

unsafe extern "C" fn js_on_key(env: napi_env, info: napi_callback_info) -> napi_value {
    if let Some(args) = unsafe { get_args::<7>(env, info) } {
        let pressed = unsafe { arg_bool(env, args[0]) };
        let key_code = unsafe { arg_i32(env, args[1]) };
        let shift = unsafe { arg_bool(env, args[2]) };
        let ctrl = unsafe { arg_bool(env, args[3]) };
        let alt = unsafe { arg_bool(env, args[4]) };
        let meta = unsafe { arg_bool(env, args[5]) };
        let unicode = unsafe { arg_i32(env, args[6]) }.max(0) as u32;
        state::app().on_key(pressed, key_code, shift, ctrl, alt, meta, unicode);
    }
    undefined(env)
}

unsafe extern "C" fn js_on_blur(env: napi_env, _info: napi_callback_info) -> napi_value {
    state::app().on_blur();
    undefined(env)
}

unsafe extern "C" fn js_get_status(env: napi_env, _info: napi_callback_info) -> napi_value {
    let status = state::app().status_json();
    ret_string(env, &status)
}

unsafe extern "C" fn js_self_test_decoder(env: napi_env, _info: napi_callback_info) -> napi_value {
    let result = state::self_test_decoder();
    ret_string(env, &result)
}

unsafe extern "C" fn js_start_hevc_demo(env: napi_env, info: napi_callback_info) -> napi_value {
    let Some([buf_val]) = (unsafe { get_args::<1>(env, info) }) else {
        return ret_bool(env, false);
    };
    let mut data: *mut c_void = ptr::null_mut();
    let mut len: usize = 0;
    if unsafe { napi_get_arraybuffer_info(env, buf_val, &mut data, &mut len) } != NAPI_OK
        || data.is_null()
        || len == 0
    {
        return ret_bool(env, false);
    }
    let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), len) }.to_vec();
    ret_bool(env, state::app().start_hevc_demo(bytes))
}

unsafe extern "C" fn js_stop_hevc_demo(env: napi_env, _info: napi_callback_info) -> napi_value {
    state::app().stop_hevc_demo();
    undefined(env)
}

unsafe extern "C" fn js_get_demo_result(env: napi_env, _info: napi_callback_info) -> napi_value {
    let result = state::app().get_demo_result();
    ret_string(env, &result)
}

const fn prop(
    name: &'static CStr,
    method: unsafe extern "C" fn(napi_env, napi_callback_info) -> napi_value,
) -> napi_property_descriptor {
    napi_property_descriptor {
        utf8name: name.as_ptr(),
        name: ptr::null_mut(),
        method: Some(method),
        getter: None,
        setter: None,
        value: ptr::null_mut(),
        attributes: NAPI_DEFAULT_METHOD,
        data: ptr::null_mut(),
    }
}

unsafe extern "C" fn init(env: napi_env, exports: napi_value) -> napi_value {
    hilog::init();
    let _ = state::app();

    let props = [
        prop(c"connect", js_connect),
        prop(c"disconnect", js_disconnect),
        prop(c"restart", js_restart),
        prop(c"setRenderScale", js_set_render_scale),
        prop(c"setDensity", js_set_density),
        prop(c"onPointer", js_on_pointer),
        prop(c"onScroll", js_on_scroll),
        prop(c"onKey", js_on_key),
        prop(c"onBlur", js_on_blur),
        prop(c"getStatus", js_get_status),
        prop(c"selfTestDecoder", js_self_test_decoder),
        prop(c"startHevcDemo", js_start_hevc_demo),
        prop(c"stopHevcDemo", js_stop_hevc_demo),
        prop(c"getDemoResult", js_get_demo_result),
    ];
    unsafe { napi_define_properties(env, exports, props.len(), props.as_ptr()) };

    // When loaded by XComponent (`libraryname: 'pippin_ohos'`), exports carries
    // `__NATIVE_XCOMPONENT_OBJ__`; when imported from ArkTS (`import ... from
    // 'libpippin_ohos.so'`), it won't. Both paths share the same singleton.
    let mut export_xc = ptr::null_mut();
    if unsafe {
        napi_get_named_property(
            env,
            exports,
            c"__NATIVE_XCOMPONENT_OBJ__".as_ptr(),
            &mut export_xc,
        )
    } == NAPI_OK
        && !export_xc.is_null()
    {
        let mut native_xc = ptr::null_mut();
        if unsafe { napi_unwrap(env, export_xc, &mut native_xc) } == NAPI_OK && !native_xc.is_null()
        {
            let rc = unsafe {
                OH_NativeXComponent_RegisterCallback(
                    native_xc.cast::<OH_NativeXComponent>(),
                    &raw mut XCOMPONENT_CB,
                )
            };
            tracing::info!("Registered XComponent callbacks (rc={rc})");
        }
    }

    let _ = NAPI_AUTO_LENGTH;
    exports
}

static mut MODULE: napi_module = napi_module {
    nm_version: NAPI_MODULE_VERSION,
    nm_flags: 0,
    nm_filename: ptr::null(),
    nm_register_func: Some(init),
    nm_modname: c"pippin_ohos".as_ptr(),
    nm_priv: ptr::null_mut(),
    reserved: [ptr::null_mut(); 4],
};

#[unsafe(no_mangle)]
unsafe extern "C" fn register_pippin_ohos() {
    unsafe { napi_module_register(&raw mut MODULE) };
}

#[used]
#[unsafe(link_section = ".init_array")]
static INIT_ARRAY: unsafe extern "C" fn() = register_pippin_ohos;
