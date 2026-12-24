//! Minimal JNI for the IME bridge. No external dependencies.
//! ASSUMPTION TO VERIFY ON DEVICE: InputConnection and
//! NativeActivity callbacks in this host run on the main thread. Avoids
//! mutable aliasing (sequential access) and is guarded after destroy.
#![allow(non_snake_case, dead_code)]

use std::ffi::{c_char, c_void};
use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering};

use crate::activity::HostState;
use crate::ffi::log_info;

type JNIEnv = *mut *const JNINativeInterface;
type JClass = *mut c_void;
type JObject = *mut c_void;
type JString = *mut c_void;
type JIntArray = *mut c_void;
type JLongArray = *mut c_void;
type JBoolean = u8;
type JInt = i32;
type JLong = i64;
type JSize = i32;
type JChar = u16;

const JNI_FALSE: JBoolean = 0;
const JNI_TRUE: JBoolean = 1;

#[repr(C)]
pub(crate) struct JNINativeInterface {
    reserved0: *mut c_void,
    reserved1: *mut c_void,
    reserved2: *mut c_void,
    reserved3: *mut c_void,
    GetVersion: unsafe extern "system" fn(JNIEnv) -> i32,
    DefineClass: *mut c_void,
    FindClass: *mut c_void,
    FromReflectedMethod: *mut c_void,
    FromReflectedField: *mut c_void,
    ToReflectedMethod: *mut c_void,
    GetSuperclass: *mut c_void,
    IsAssignableFrom: *mut c_void,
    ToReflectedField: *mut c_void,
    Throw: *mut c_void,
    ThrowNew: *mut c_void,
    ExceptionOccurred: unsafe extern "system" fn(JNIEnv) -> JObject,
    ExceptionDescribe: *mut c_void,
    ExceptionClear: unsafe extern "system" fn(JNIEnv),
    FatalError: *mut c_void,
    PushLocalFrame: *mut c_void,
    PopLocalFrame: *mut c_void,
    NewGlobalRef: *mut c_void,
    DeleteGlobalRef: *mut c_void,
    DeleteLocalRef: unsafe extern "system" fn(JNIEnv, JObject),
    IsSameObject: *mut c_void,
    NewLocalRef: *mut c_void,
    EnsureLocalCapacity: *mut c_void,
    AllocObject: *mut c_void,
    NewObject: *mut c_void,
    NewObjectV: *mut c_void,
    NewObjectA: *mut c_void,
    GetObjectClass: unsafe extern "system" fn(JNIEnv, JObject) -> JClass,
    IsInstanceOf: *mut c_void,
    GetMethodID:
        unsafe extern "system" fn(JNIEnv, JClass, *const c_char, *const c_char) -> *mut c_void,
    CallObjectMethod: *mut c_void,
    CallObjectMethodV: *mut c_void,
    CallObjectMethodA: *mut c_void,
    CallBooleanMethod: *mut c_void,
    CallBooleanMethodV: *mut c_void,
    CallBooleanMethodA: *mut c_void,
    CallByteMethod: *mut c_void,
    CallByteMethodV: *mut c_void,
    CallByteMethodA: *mut c_void,
    CallCharMethod: *mut c_void,
    CallCharMethodV: *mut c_void,
    CallCharMethodA: *mut c_void,
    CallShortMethod: *mut c_void,
    CallShortMethodV: *mut c_void,
    CallShortMethodA: *mut c_void,
    CallIntMethod: *mut c_void,
    CallIntMethodV: *mut c_void,
    CallIntMethodA: *mut c_void,
    CallLongMethod: *mut c_void,
    CallLongMethodV: *mut c_void,
    CallLongMethodA: *mut c_void,
    CallFloatMethod: *mut c_void,
    CallFloatMethodV: *mut c_void,
    CallFloatMethodA: *mut c_void,
    CallDoubleMethod: *mut c_void,
    CallDoubleMethodV: *mut c_void,
    CallDoubleMethodA: *mut c_void,
    CallVoidMethod: *mut c_void,
    CallVoidMethodV: *mut c_void,
    CallVoidMethodA: unsafe extern "system" fn(JNIEnv, JObject, *mut c_void, *const c_void),
    CallNonvirtualObjectMethod: *mut c_void,
    CallNonvirtualObjectMethodV: *mut c_void,
    CallNonvirtualObjectMethodA: *mut c_void,
    CallNonvirtualBooleanMethod: *mut c_void,
    CallNonvirtualBooleanMethodV: *mut c_void,
    CallNonvirtualBooleanMethodA: *mut c_void,
    CallNonvirtualByteMethod: *mut c_void,
    CallNonvirtualByteMethodV: *mut c_void,
    CallNonvirtualByteMethodA: *mut c_void,
    CallNonvirtualCharMethod: *mut c_void,
    CallNonvirtualCharMethodV: *mut c_void,
    CallNonvirtualCharMethodA: *mut c_void,
    CallNonvirtualShortMethod: *mut c_void,
    CallNonvirtualShortMethodV: *mut c_void,
    CallNonvirtualShortMethodA: *mut c_void,
    CallNonvirtualIntMethod: *mut c_void,
    CallNonvirtualIntMethodV: *mut c_void,
    CallNonvirtualIntMethodA: *mut c_void,
    CallNonvirtualLongMethod: *mut c_void,
    CallNonvirtualLongMethodV: *mut c_void,
    CallNonvirtualLongMethodA: *mut c_void,
    CallNonvirtualFloatMethod: *mut c_void,
    CallNonvirtualFloatMethodV: *mut c_void,
    CallNonvirtualFloatMethodA: *mut c_void,
    CallNonvirtualDoubleMethod: *mut c_void,
    CallNonvirtualDoubleMethodV: *mut c_void,
    CallNonvirtualDoubleMethodA: *mut c_void,
    CallNonvirtualVoidMethod: *mut c_void,
    CallNonvirtualVoidMethodV: *mut c_void,
    CallNonvirtualVoidMethodA: *mut c_void,
    GetFieldID: *mut c_void,
    GetObjectField: *mut c_void,
    GetBooleanField: *mut c_void,
    GetByteField: *mut c_void,
    GetCharField: *mut c_void,
    GetShortField: *mut c_void,
    GetIntField: *mut c_void,
    GetLongField: *mut c_void,
    GetFloatField: *mut c_void,
    GetDoubleField: *mut c_void,
    SetObjectField: *mut c_void,
    SetBooleanField: *mut c_void,
    SetByteField: *mut c_void,
    SetCharField: *mut c_void,
    SetShortField: *mut c_void,
    SetIntField: *mut c_void,
    SetLongField: *mut c_void,
    SetFloatField: *mut c_void,
    SetDoubleField: *mut c_void,
    GetStaticMethodID: *mut c_void,
    CallStaticObjectMethod: *mut c_void,
    CallStaticObjectMethodV: *mut c_void,
    CallStaticObjectMethodA: *mut c_void,
    CallStaticBooleanMethod: *mut c_void,
    CallStaticBooleanMethodV: *mut c_void,
    CallStaticBooleanMethodA: *mut c_void,
    CallStaticByteMethod: *mut c_void,
    CallStaticByteMethodV: *mut c_void,
    CallStaticByteMethodA: *mut c_void,
    CallStaticCharMethod: *mut c_void,
    CallStaticCharMethodV: *mut c_void,
    CallStaticCharMethodA: *mut c_void,
    CallStaticShortMethod: *mut c_void,
    CallStaticShortMethodV: *mut c_void,
    CallStaticShortMethodA: *mut c_void,
    CallStaticIntMethod: *mut c_void,
    CallStaticIntMethodV: *mut c_void,
    CallStaticIntMethodA: *mut c_void,
    CallStaticLongMethod: *mut c_void,
    CallStaticLongMethodV: *mut c_void,
    CallStaticLongMethodA: *mut c_void,
    CallStaticFloatMethod: *mut c_void,
    CallStaticFloatMethodV: *mut c_void,
    CallStaticFloatMethodA: *mut c_void,
    CallStaticDoubleMethod: *mut c_void,
    CallStaticDoubleMethodV: *mut c_void,
    CallStaticDoubleMethodA: *mut c_void,
    CallStaticVoidMethod: *mut c_void,
    CallStaticVoidMethodV: *mut c_void,
    CallStaticVoidMethodA: *mut c_void,
    GetStaticFieldID: *mut c_void,
    GetStaticObjectField: *mut c_void,
    GetStaticBooleanField: *mut c_void,
    GetStaticByteField: *mut c_void,
    GetStaticCharField: *mut c_void,
    GetStaticShortField: *mut c_void,
    GetStaticIntField: *mut c_void,
    GetStaticLongField: *mut c_void,
    GetStaticFloatField: *mut c_void,
    GetStaticDoubleField: *mut c_void,
    SetStaticObjectField: *mut c_void,
    SetStaticBooleanField: *mut c_void,
    SetStaticByteField: *mut c_void,
    SetStaticCharField: *mut c_void,
    SetStaticShortField: *mut c_void,
    SetStaticIntField: *mut c_void,
    SetStaticLongField: *mut c_void,
    SetStaticFloatField: *mut c_void,
    SetStaticDoubleField: *mut c_void,
    NewString: unsafe extern "system" fn(JNIEnv, *const JChar, JSize) -> JString,
    GetStringLength: unsafe extern "system" fn(JNIEnv, JString) -> JSize,
    GetStringChars: unsafe extern "system" fn(JNIEnv, JString, *mut JBoolean) -> *const JChar,
    ReleaseStringChars: unsafe extern "system" fn(JNIEnv, JString, *const JChar),
    NewStringUTF: unsafe extern "system" fn(JNIEnv, *const u8) -> JString,
    GetStringUTFLength: *mut c_void,
    GetStringUTFChars: *mut c_void,
    ReleaseStringUTFChars: *mut c_void,
    GetArrayLength: unsafe extern "system" fn(JNIEnv, *mut c_void) -> JSize,
    NewObjectArray: *mut c_void,
    GetObjectArrayElement: *mut c_void,
    SetObjectArrayElement: *mut c_void,
    NewBooleanArray: *mut c_void,
    NewByteArray: *mut c_void,
    NewCharArray: *mut c_void,
    NewShortArray: *mut c_void,
    NewIntArray: unsafe extern "system" fn(JNIEnv, JSize) -> JIntArray,
    NewLongArray: unsafe extern "system" fn(JNIEnv, JSize) -> JLongArray,
    NewFloatArray: *mut c_void,
    NewDoubleArray: *mut c_void,
    GetBooleanArrayElements: *mut c_void,
    GetByteArrayElements: *mut c_void,
    GetCharArrayElements: *mut c_void,
    GetShortArrayElements: *mut c_void,
    GetIntArrayElements: *mut c_void,
    GetLongArrayElements: *mut c_void,
    GetFloatArrayElements: *mut c_void,
    GetDoubleArrayElements: *mut c_void,
    ReleaseBooleanArrayElements: *mut c_void,
    ReleaseByteArrayElements: *mut c_void,
    ReleaseCharArrayElements: *mut c_void,
    ReleaseShortArrayElements: *mut c_void,
    ReleaseIntArrayElements: *mut c_void,
    ReleaseLongArrayElements: *mut c_void,
    ReleaseFloatArrayElements: *mut c_void,
    ReleaseDoubleArrayElements: *mut c_void,
    GetBooleanArrayRegion: *mut c_void,
    GetByteArrayRegion: *mut c_void,
    GetCharArrayRegion: *mut c_void,
    GetShortArrayRegion: *mut c_void,
    GetIntArrayRegion: *mut c_void,
    GetLongArrayRegion: *mut c_void,
    GetFloatArrayRegion: *mut c_void,
    GetDoubleArrayRegion: *mut c_void,
    SetBooleanArrayRegion: *mut c_void,
    SetByteArrayRegion: *mut c_void,
    SetCharArrayRegion: *mut c_void,
    SetShortArrayRegion: *mut c_void,
    SetIntArrayRegion: unsafe extern "system" fn(JNIEnv, JIntArray, JSize, JSize, *const JInt),
    SetLongArrayRegion: unsafe extern "system" fn(JNIEnv, JLongArray, JSize, JSize, *const JLong),
}

static HOST_STATE: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static HOST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(super) fn register_host_state_raw(state: *mut c_void) {
    HOST_STATE.store(state, Ordering::SeqCst);
    log_info("ime: host state registered for JNI");
}
pub(super) fn clear_host_state() {
    HOST_STATE.store(ptr::null_mut(), Ordering::SeqCst);
    log_info("ime: host state cleared");
}

/// Detaches the host state for destruction (SEC-01,
/// Phase M00.1): under `HOST_LOCK`, unregisters the
/// global and swaps `activity.instance` to null,
/// returning the raw pointer for the caller to drop
/// *outside* the lock.
///
/// Why this shape: every accessor (`with_state_mut`
/// closures and `wake_from_worker`) loads `HOST_STATE`
/// only while holding `HOST_LOCK` (blocking or try-lock
/// respectively), so once this returns, no thread can
/// obtain the pointer again — in-flight closures either
/// finished before we acquired the lock or will observe
/// null afterwards. Dropping outside the lock keeps app
/// `Drop` reentrancy safe (a Drop that calls a JNI entry
/// sees null state instead of deadlocking on the mutex).
/// Previously `onDestroy` cleared and freed without the
/// lock, racing a worker wake that had already loaded
/// the pointer: a use-after-free.
pub(super) fn detach_host_state_for_destroy(
    activity: *mut crate::ffi::ANativeActivity,
) -> *mut c_void {
    let _guard = HOST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    clear_host_state();
    // SAFETY: activity is the framework-owned ANativeActivity
    // passed to onDestroy; instance is ours until here.
    unsafe {
        let raw = (*activity).instance;
        (*activity).instance = ptr::null_mut();
        raw
    }
}

fn with_state_mut<R>(f: impl FnOnce(&mut HostState<crate::HostApp>) -> R) -> Option<R> {
    let _guard = match HOST_LOCK.lock() {
        Ok(guard) => guard,
        Err(_) => {
            // Poisoned by a contained panic: refusing access
            // is deliberate (see `jni_guard`); state may be
            // inconsistent and entries degrade to defaults.
            // Entries run several times per frame: one line is
            // enough and keeps the panic message in the log buffer.
            static LOGGED: std::sync::Once = std::sync::Once::new();
            LOGGED.call_once(|| {
                log_info("jni: host lock poisoned; state access suspended");
            });
            return None;
        }
    };
    let p = HOST_STATE.load(Ordering::SeqCst);
    if p.is_null() {
        return None;
    }
    // SAFETY: pointer installed by install and cleared in onDestroy before drop.
    // The mutex serializes JNI/callback access; no reference is held across reentry.
    let state = unsafe { &mut *(p as *mut HostState<crate::HostApp>) };
    let result = f(state);
    // RT-03 epilogue: a completion landing while this closure held the
    // lock dropped its worker wake (`try_lock` in `wake_from_worker`).
    // Re-request a frame when work is pending so delivery cannot be
    // stranded until the next unrelated input. The window/activity
    // guards mirror `HostState::request_frame`, so suspension and
    // pre-window states stay idle instead of spinning.
    #[cfg(target_os = "android")]
    if state.window.is_some()
        && state
            .runtime
            .as_ref()
            .is_some_and(|runtime| runtime.is_active() && runtime.tasks().has_pending())
    {
        // SAFETY: state is installed and the host lock is held, so the
        // activity/vm pair belongs to the live activity.
        unsafe { request_frame_from_vm(state.vm as usize, state.activity as usize) };
    }
    Some(result)
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeActivity_nativePollLiveText(
    _env: JNIEnv,
    _class: JClass,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // Live-text polling is a debug-only dev feature.
        #[cfg(debug_assertions)]
        with_state_mut(|state| state.poll_live_text());
    }));
}

pub(super) fn call_activity_void(_method: &'static [u8]) {
    // No-op: NDK show/hide soft input is used from activity.rs.
    // Java side polls editor activity state for restartInput.
}

#[cfg(target_os = "android")]
pub(super) unsafe fn request_frame(activity: *mut crate::ffi::ANativeActivity) {
    // SAFETY: the callback runs on the main thread with the activity alive.
    // Java only posts a callback, without entering Rust in this call.
    unsafe {
        let env = (*activity).env as JNIEnv;
        request_frame_with_env(activity, env);
    }
}

#[cfg(target_os = "android")]
unsafe fn request_frame_with_env(activity: *mut crate::ffi::ANativeActivity, env: JNIEnv) {
    // SAFETY: caller guarantees `env` is valid for the
    // calling thread and the activity is alive.
    unsafe {
        if env.is_null() || activity.is_null() {
            return;
        }
        let object = (*activity).clazz;
        let fns = jni(env);
        let class = (fns.GetObjectClass)(env, object);
        if class.is_null() {
            clear_pending_exception(env, "request_frame GetObjectClass");
            return;
        }
        let method = (fns.GetMethodID)(env, class, c"requestKairuxFrame".as_ptr(), c"()V".as_ptr());
        if method.is_null() {
            clear_pending_exception(env, "request_frame GetMethodID");
            log_info("Android frame callback not found");
        } else {
            (fns.CallVoidMethodA)(env, object, method, ptr::null());
            clear_pending_exception(env, "request_frame CallVoidMethodA");
        }
        (fns.DeleteLocalRef)(env, class);
    }
}

/// Calls `ImeActivity.kairuxExplore(x, y)`.
#[cfg(target_os = "android")]
pub(super) unsafe fn notify_explore(activity: *mut crate::ffi::ANativeActivity, x: f32, y: f32) {
    // `jvalue` is an 8-byte union; a jfloat fills its low half.
    #[repr(C)]
    union JValue {
        float: f32,
        long: i64,
    }
    // SAFETY: the callback runs on the main thread with the activity
    // alive; Java only posts a task, without entering Rust in this call.
    unsafe {
        let env = (*activity).env as JNIEnv;
        let fns = jni(env);
        let object = (*activity).clazz;
        let class = (fns.GetObjectClass)(env, object);
        if class.is_null() {
            clear_pending_exception(env, "explore GetObjectClass");
            return;
        }
        let method =
            (fns.GetMethodID)(env, class, c"kairuxExplore".as_ptr(), c"(FF)V".as_ptr());
        if !method.is_null() {
            let mut arguments = [JValue { long: 0 }, JValue { long: 0 }];
            arguments[0].float = x;
            arguments[1].float = y;
            (fns.CallVoidMethodA)(env, object, method, arguments.as_ptr().cast());
        }
        clear_pending_exception(env, "explore kairuxExplore");
        (fns.DeleteLocalRef)(env, class);
    }
}

/// Wakes the UI thread from a task worker thread (Phase
/// 07E): attaches the worker to the VM, posts a frame
/// request and detaches. Guarded by the host lock and the
/// registered state identity, so completions landing after
/// `onDestroy` are dropped instead of touching a dead
/// activity.
#[cfg(target_os = "android")]
pub(super) fn wake_from_worker(vm: usize, activity: usize) {
    // try_lock, never block: if the UI thread already
    // holds the host lock (e.g. a cancel enqueued from a
    // click handler), its current cycle presents and the
    // next frame_wait (ZERO with pending completions)
    // re-frames — waking again would deadlock.
    let _guard = match HOST_LOCK.try_lock() {
        Ok(guard) => guard,
        Err(std::sync::TryLockError::WouldBlock) => return,
        Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
    };
    let p = HOST_STATE.load(Ordering::SeqCst);
    if p.is_null() || vm == 0 || activity == 0 {
        return;
    }
    // SAFETY: HOST_STATE is installed before callbacks and
    // cleared in onDestroy under the same lock discipline.
    let state = unsafe { &*(p as *mut HostState<crate::HostApp>) };
    if state.activity as usize != activity || state.vm as usize != vm {
        return;
    }
    // SAFETY: identity verified above under the host lock.
    unsafe { request_frame_from_vm(vm, activity) }
}

#[cfg(target_os = "android")]
/// Requests a frame from any thread (RT-03 extraction): attaches the
/// current thread to the VM when needed, posts the frame request and
/// detaches only threads attached here. The caller must guarantee the
/// activity is alive (host lock held with installed state).
unsafe fn request_frame_from_vm(vm: usize, activity: usize) {
    unsafe {
        let vm_ptr = vm as *mut c_void;
        let table = *(vm_ptr as *const *const *const c_void);
        if table.is_null() {
            return;
        }
        type AttachFn =
            unsafe extern "system" fn(*mut c_void, *mut *mut c_void, *mut c_void) -> i32;
        type DetachFn = unsafe extern "system" fn(*mut c_void) -> i32;
        // JavaVMInvokeInterface layout: 3 reserved slots,
        // DestroyJavaVM (3), AttachCurrentThread (4),
        // DetachCurrentThread (5), GetEnv (6), ...
        // GetEnv first (index 6): wake callbacks can also
        // fire on already-attached threads (e.g. a cancel
        // enqueued from a UI handler). Only threads we
        // attach ourselves get detached afterwards —
        // detaching the VM's own main thread is fatal.
        type GetEnvFn =
            unsafe extern "system" fn(*mut c_void, *mut *mut c_void, i32) -> i32;
        let get_env_raw = table.add(6).read();
        if get_env_raw.is_null() {
            return;
        }
        let get_env: GetEnvFn = std::mem::transmute_copy(&get_env_raw);
        let mut env: *mut c_void = ptr::null_mut();
        // GetEnv takes the desired JNI version by value
        // (JNI_VERSION_1_6); passing 0 fails with EVERSION
        // and would wrongly take the attach path on the
        // main thread (then detach it: fatal).
        let attached_here = if get_env(vm_ptr, &mut env, 0x0001_0006) == 0
            && !env.is_null()
        {
            false
        } else {
            let attach_raw = table.add(4).read();
            if attach_raw.is_null() {
                return;
            }
            let attach: AttachFn = std::mem::transmute_copy(&attach_raw);
            if attach(vm_ptr, &mut env, ptr::null_mut()) != 0 || env.is_null() {
                return;
            }
            true
        };
        request_frame_with_env(activity as *mut crate::ffi::ANativeActivity, env as JNIEnv);
        if attached_here {
            let detach_raw = table.add(5).read();
            if !detach_raw.is_null() {
                let detach: DetachFn = std::mem::transmute_copy(&detach_raw);
                detach(vm_ptr);
            }
        }
    }
}

// --- Android clipboard provider (M10.2) -------------------------------------
// ClipboardService backed by the activity's ClipboardManager via
// instance methods on ImeActivity (the `requestKairuxFrame`
// pattern: GetObjectClass on the activity object, never
// FindClass from an attached thread). Calls originate from host
// dispatch on the activity main thread while the state is
// installed; the identity check mirrors `wake_from_worker`.
// Reads happen only on explicit editing actions (paste), never
// polled, and payloads are never logged.

#[cfg(target_os = "android")]
pub(super) struct AndroidClipboard {
    vm: usize,
    activity: usize,
}

#[cfg(target_os = "android")]
impl AndroidClipboard {
    pub(super) fn new(vm: usize, activity: usize) -> Self {
        Self { vm, activity }
    }

    fn with_activity<R>(&self, f: impl FnOnce(JNIEnv, JObject) -> R) -> Option<R> {
        // SAFETY (identity): HOST_STATE is installed before
        // callbacks and cleared in onDestroy before the state is
        // freed; provider calls come from host dispatch while
        // that state is live. The stored addresses are compared
        // as integers against the installed state before any
        // dereference.
        let ptr = HOST_STATE.load(Ordering::SeqCst);
        if ptr.is_null() || self.vm == 0 || self.activity == 0 {
            return None;
        }
        let state = unsafe { &*(ptr as *mut HostState<crate::HostApp>) };
        if state.vm as usize != self.vm || state.activity as usize != self.activity {
            return None;
        }
        let activity_ptr = self.activity as *mut crate::ffi::ANativeActivity;
        if activity_ptr.is_null() {
            return None;
        }
        // SAFETY: activity is the framework-owned ANativeActivity
        // for the installed state; its `clazz` object is owned
        // by the NDK for the activity lifetime.
        let clazz = unsafe { (*activity_ptr).clazz };
        if clazz.is_null() {
            return None;
        }
        // Env acquisition mirrors `request_frame_from_vm`:
        // GetEnv (index 6) first; attach (index 4) only when the
        // thread is unattached, and detach (index 5) only then.
        unsafe {
            let vm_ptr = self.vm as *mut c_void;
            let table = *(vm_ptr as *const *const *const c_void);
            if table.is_null() {
                return None;
            }
            type GetEnvFn =
                unsafe extern "system" fn(*mut c_void, *mut *mut c_void, i32) -> i32;
            type AttachFn =
                unsafe extern "system" fn(*mut c_void, *mut *mut c_void, *mut c_void) -> i32;
            type DetachFn = unsafe extern "system" fn(*mut c_void) -> i32;
            let get_env_raw = table.add(6).read();
            if get_env_raw.is_null() {
                return None;
            }
            let get_env: GetEnvFn = std::mem::transmute_copy(&get_env_raw);
            let mut env: *mut c_void = ptr::null_mut();
            let attached_here =
                if get_env(vm_ptr, &mut env, 0x0001_0006) == 0 && !env.is_null() {
                    false
                } else {
                    let attach_raw = table.add(4).read();
                    if attach_raw.is_null() {
                        return None;
                    }
                    let attach: AttachFn = std::mem::transmute_copy(&attach_raw);
                    if attach(vm_ptr, &mut env, ptr::null_mut()) != 0 || env.is_null() {
                        return None;
                    }
                    true
                };
            let result = f(env as JNIEnv, clazz);
            if attached_here {
                let detach_raw = table.add(5).read();
                if !detach_raw.is_null() {
                    let detach: DetachFn = std::mem::transmute_copy(&detach_raw);
                    detach(vm_ptr);
                }
            }
            Some(result)
        }
    }
}

#[cfg(target_os = "android")]
fn truncate_bytes(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[cfg(target_os = "android")]
impl kairux::editing::Clipboard for AndroidClipboard {
    fn set_text(&self, text: &str) {
        let text = truncate_bytes(text, kairux::editing::MAX_PASTE_BYTES);
        let _ = self.with_activity(|env, object| unsafe {
            let fns = jni(env);
            let class = (fns.GetObjectClass)(env, object);
            if class.is_null() {
                clear_pending_exception(env, "clipboard set GetObjectClass");
                return;
            }
            let method = (fns.GetMethodID)(
                env,
                class,
                c"kairuxClipboardSetText".as_ptr(),
                c"(Ljava/lang/String;)Z".as_ptr(),
            );
            if method.is_null() {
                clear_pending_exception(env, "clipboard set GetMethodID");
                (fns.DeleteLocalRef)(env, class);
                return;
            }
            let jtext = new_jstring(env, text);
            if jtext.is_null() {
                (fns.DeleteLocalRef)(env, class);
                return;
            }
            type CallBooleanFn = unsafe extern "system" fn(
                JNIEnv,
                JObject,
                *mut c_void,
                *const c_void,
            ) -> u8;
            let call: CallBooleanFn = std::mem::transmute_copy(&fns.CallBooleanMethodA);
            let args: [*const c_void; 1] = [jtext as *const c_void];
            let _ = call(env, object, method, args.as_ptr() as *const c_void);
            clear_pending_exception(env, "clipboard set CallBooleanMethodA");
            (fns.DeleteLocalRef)(env, jtext);
            (fns.DeleteLocalRef)(env, class);
        });
    }

    fn get_text(&self) -> Option<String> {
        self.with_activity(|env, object| unsafe {
            let fns = jni(env);
            let class = (fns.GetObjectClass)(env, object);
            if class.is_null() {
                clear_pending_exception(env, "clipboard get GetObjectClass");
                return None;
            }
            let method = (fns.GetMethodID)(
                env,
                class,
                c"kairuxClipboardGetText".as_ptr(),
                c"()Ljava/lang/String;".as_ptr(),
            );
            if method.is_null() {
                clear_pending_exception(env, "clipboard get GetMethodID");
                (fns.DeleteLocalRef)(env, class);
                return None;
            }
            type CallObjectFn = unsafe extern "system" fn(
                JNIEnv,
                JObject,
                *mut c_void,
                *const c_void,
            ) -> JObject;
            let call: CallObjectFn = std::mem::transmute_copy(&fns.CallObjectMethodA);
            let result = call(env, object, method, ptr::null());
            clear_pending_exception(env, "clipboard get CallObjectMethodA");
            (fns.DeleteLocalRef)(env, class);
            if result.is_null() {
                return None;
            }
            let text = read_jstring(env, result);
            (fns.DeleteLocalRef)(env, result);
            Some(truncate_bytes(&text, kairux::editing::MAX_PASTE_BYTES).to_string())
        })
        .flatten()
    }
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeActivity_nativeFrame(
    _env: JNIEnv,
    _class: JClass,
) {
    let _ = std::panic::catch_unwind(|| {
        with_state_mut(|state| state.on_frame());
    });
}

unsafe fn jni(env: JNIEnv) -> &'static JNINativeInterface {
    unsafe { &**env }
}

/// Checks for a pending Java exception and, if present,
/// clears it (logging first). JNI contract (SEC-03/H-02):
/// calling further JNI functions with an exception pending
/// is UB/abort-prone, so fallible boundaries route through
/// here and degrade to safe defaults instead. The throwable
/// local reference from `ExceptionOccurred` is released.
/// Callers guarantee `env` is valid for this thread.
unsafe fn clear_pending_exception(env: JNIEnv, context: &str) {
    if env.is_null() {
        return;
    }
    // SAFETY: env validity is the caller's contract; the
    // function pointers come from the VM's own table.
    unsafe {
        let fns = jni(env);
        let occurred = (fns.ExceptionOccurred)(env);
        if !occurred.is_null() {
            (fns.ExceptionClear)(env);
            (fns.DeleteLocalRef)(env, occurred);
            log_info(&format!("jni: cleared pending exception at {context}"));
        }
    }
}

/// Panic containment for JNI entry points (SEC-04/H-02):
/// a Rust panic must never unwind across the foreign ABI.
/// The guarded body runs under `catch_unwind`; on panic the
/// entry logs and returns its safe default. Note the host
/// lock poisons on unwind through `with_state_mut`, which
/// suspends further state access (entries degrade to
/// defaults) instead of trusting possibly inconsistent
/// state — deliberate circuit-breaker behavior.
macro_rules! jni_guard {
    ($name:literal, $default:expr, $body:block) => {{
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| $body)) {
            Ok(value) => value,
            Err(_) => {
                log_info(concat!("jni: contained panic in ", $name));
                $default
            }
        }
    }};
}

unsafe fn read_jstring(env: JNIEnv, s: JString) -> String {
    if s.is_null() || env.is_null() {
        return String::new();
    }
    let fns = unsafe { jni(env) };
    let len = unsafe { (fns.GetStringLength)(env, s) };
    if len < 0 {
        unsafe { clear_pending_exception(env, "read_jstring GetStringLength") };
        return String::new();
    }
    let chars = unsafe { (fns.GetStringChars)(env, s, ptr::null_mut()) };
    if chars.is_null() {
        unsafe { clear_pending_exception(env, "read_jstring GetStringChars") };
        return String::new();
    }
    let slice = unsafe { std::slice::from_raw_parts(chars, len as usize) };
    let out = String::from_utf16_lossy(slice);
    unsafe { (fns.ReleaseStringChars)(env, s, chars) };
    out
}

unsafe fn new_jstring(env: JNIEnv, s: &str) -> JString {
    if env.is_null() {
        return ptr::null_mut();
    }
    let utf16: Vec<u16> = s.encode_utf16().collect();
    let fns = unsafe { jni(env) };
    let out = unsafe { (fns.NewString)(env, utf16.as_ptr(), utf16.len() as JSize) };
    if out.is_null() {
        unsafe { clear_pending_exception(env, "new_jstring NewString") };
    }
    out
}

unsafe fn new_int_array2(env: JNIEnv, a: i32, b: i32) -> JIntArray {
    if env.is_null() {
        return ptr::null_mut();
    }
    let fns = unsafe { jni(env) };
    let arr = unsafe { (fns.NewIntArray)(env, 2) };
    if arr.is_null() {
        unsafe { clear_pending_exception(env, "new_int_array2") };
        return ptr::null_mut();
    }
    let vals = [a as JInt, b as JInt];
    unsafe { (fns.SetIntArrayRegion)(env, arr, 0, 2, vals.as_ptr()) };
    if unsafe { exception_pending(env) } {
        unsafe { clear_pending_exception(env, "new_int_array2 SetIntArrayRegion") };
        unsafe { (fns.DeleteLocalRef)(env, arr) };
        return ptr::null_mut();
    }
    arr
}

unsafe fn new_long_array2(env: JNIEnv, a: i64, b: i64) -> JLongArray {
    if env.is_null() {
        return ptr::null_mut();
    }
    let fns = unsafe { jni(env) };
    let arr = unsafe { (fns.NewLongArray)(env, 2) };
    if arr.is_null() {
        unsafe { clear_pending_exception(env, "new_long_array2") };
        return ptr::null_mut();
    }
    let vals = [a as JLong, b as JLong];
    unsafe { (fns.SetLongArrayRegion)(env, arr, 0, 2, vals.as_ptr()) };
    if unsafe { exception_pending(env) } {
        unsafe { clear_pending_exception(env, "new_long_array2 SetLongArrayRegion") };
        unsafe { (fns.DeleteLocalRef)(env, arr) };
        return ptr::null_mut();
    }
    arr
}

/// Whether a Java exception is currently pending.
unsafe fn exception_pending(env: JNIEnv) -> bool {
    if env.is_null() {
        return false;
    }
    // SAFETY: env validity is the caller's contract.
    unsafe { !(jni(env).ExceptionOccurred)(env).is_null() }
}

fn snapshot() -> (u64, u64, String, usize, usize, Option<(usize, usize)>) {
    with_state_mut(|state| state.runtime.as_mut().map(|runtime| runtime.ime_snapshot()))
        .and_then(|snapshot| snapshot)
        .unwrap_or((
        0,
        0,
        String::new(),
        0,
        0,
        None,
    ))
}

fn active() -> bool {
    with_state_mut(|state| {
        state
            .runtime
            .as_ref()
            .map_or(false, |runtime| runtime.focused_widget().is_some())
    })
    .unwrap_or(false)
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeBridge_nativeIsTextEditorActive(
    _env: JNIEnv,
    _class: JClass,
) -> JBoolean {
    jni_guard!("nativeIsTextEditorActive", JNI_FALSE, {
    let ok = with_state_mut(|state| {
        state
            .runtime
            .as_ref()
            .map_or(false, |runtime| runtime.has_active_text_editor())
    })
    .unwrap_or(false);
    if ok { JNI_TRUE } else { JNI_FALSE }

    })
}


#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeBridge_nativeIsMultilineEditor(
    _env: JNIEnv,
    _class: JClass,
) -> JBoolean {
    jni_guard!("nativeIsMultilineEditor", JNI_FALSE, {
    let ok = with_state_mut(|state| {
        state
            .runtime
            .as_mut()
            .map_or(false, |runtime| runtime.ime_editor_multiline())
    })
    .unwrap_or(false);
    if ok { JNI_TRUE } else { JNI_FALSE }

    })
}


#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeBridge_nativeGetSelectionUtf16(
    env: JNIEnv,
    _class: JClass,
) -> JIntArray {
    jni_guard!("nativeGetSelectionUtf16", ptr::null_mut(), {
    let (_s, _g, _t, ss, se, _c) = snapshot();
    unsafe { new_int_array2(env, ss as i32, se as i32) }

    })
}


#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeBridge_nativeGetImeSession(
    env: JNIEnv,
    _class: JClass,
) -> JLongArray {
    jni_guard!("nativeGetImeSession", ptr::null_mut(), {
    let (s, g, _t, _ss, _se, _c) = snapshot();
    unsafe { new_long_array2(env, s as i64, g as i64) }

    })
}


#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeBridge_nativeGetTextBeforeCursor(
    env: JNIEnv,
    _class: JClass,
    n: JInt,
    _flags: JInt,
) -> JString {
    jni_guard!("nativeGetTextBeforeCursor", ptr::null_mut(), {
    let (_s, _g, text, ss, _se, _c) = snapshot();
    let n = (n.max(0)) as usize;
    let chars: Vec<u16> = text.encode_utf16().collect();
    let start = ss.saturating_sub(n);
    let slice: String =
        String::from_utf16_lossy(&chars[start.min(chars.len())..ss.min(chars.len())]);
    unsafe { new_jstring(env, &slice) }

    })
}


#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeBridge_nativeGetTextAfterCursor(
    env: JNIEnv,
    _class: JClass,
    n: JInt,
    _flags: JInt,
) -> JString {
    jni_guard!("nativeGetTextAfterCursor", ptr::null_mut(), {
    let (_s, _g, text, _ss, se, _c) = snapshot();
    let n = (n.max(0)) as usize;
    let chars: Vec<u16> = text.encode_utf16().collect();
    let end = (se + n).min(chars.len());
    let slice: String = String::from_utf16_lossy(&chars[se.min(chars.len())..end]);
    unsafe { new_jstring(env, &slice) }

    })
}


#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeBridge_nativeGetSelectedText(
    env: JNIEnv,
    _class: JClass,
    _flags: JInt,
) -> JString {
    jni_guard!("nativeGetSelectedText", ptr::null_mut(), {
    let (_s, _g, text, ss, se, _c) = snapshot();
    if ss == se {
        return ptr::null_mut();
    }
    let chars: Vec<u16> = text.encode_utf16().collect();
    let slice: String = String::from_utf16_lossy(&chars[ss.min(chars.len())..se.min(chars.len())]);
    unsafe { new_jstring(env, &slice) }

    })
}


fn dispatch_ime(event: kairux::runtime::Event) -> bool {
    with_state_mut(|state| {
        let outcome = {
            let Some(runtime) = &mut state.runtime else {
                return false;
            };
            runtime.dispatch(event)
        };
        match outcome {
            Ok(outcome) => {
                state.after_outcome(outcome);
                true
            }
            Err(err) => {
                log_info(&format!("ime dispatch: {err}"));
                false
            }
        }
    })
    .unwrap_or(false)
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeBridge_nativeCommitText(
    env: JNIEnv,
    _class: JClass,
    text: JString,
    new_cursor_position: JInt,
) -> JBoolean {
    jni_guard!("nativeCommitText", JNI_FALSE, {
    let (session, target_generation, _, _, _, _) = snapshot();
    let text = unsafe { read_jstring(env, text) };
    let ok = dispatch_ime(kairux::runtime::Event::ImeCommitText {
        text,
        new_cursor_position,
        session,
        target_generation,
    });
    if ok { JNI_TRUE } else { JNI_FALSE }

    })
}


#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeBridge_nativeSetComposingText(
    env: JNIEnv,
    _class: JClass,
    text: JString,
    new_cursor_position: JInt,
) -> JBoolean {
    jni_guard!("nativeSetComposingText", JNI_FALSE, {
    let (session, target_generation, _, _, _, _) = snapshot();
    let text = unsafe { read_jstring(env, text) };
    let ok = dispatch_ime(kairux::runtime::Event::ImeSetComposing {
        text,
        new_cursor_position,
        session,
        target_generation,
    });
    if ok { JNI_TRUE } else { JNI_FALSE }

    })
}


#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeBridge_nativeSetComposingRegion(
    _env: JNIEnv,
    _class: JClass,
    start: JInt,
    end: JInt,
) -> JBoolean {
    jni_guard!("nativeSetComposingRegion", JNI_FALSE, {
    let (session, target_generation, _, _, _, _) = snapshot();
    let ok = dispatch_ime(kairux::runtime::Event::ImeSetComposingRegion {
        start_utf16: start.max(0) as usize,
        end_utf16: end.max(0) as usize,
        session,
        target_generation,
    });
    if ok { JNI_TRUE } else { JNI_FALSE }

    })
}


#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeBridge_nativeFinishComposingText(
    _env: JNIEnv,
    _class: JClass,
) -> JBoolean {
    jni_guard!("nativeFinishComposingText", JNI_FALSE, {
    let (session, target_generation, _, _, _, _) = snapshot();
    let ok = dispatch_ime(kairux::runtime::Event::ImeFinishComposing {
        session,
        target_generation,
    });
    if ok { JNI_TRUE } else { JNI_FALSE }

    })
}


#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeBridge_nativeSetSelection(
    _env: JNIEnv,
    _class: JClass,
    start: JInt,
    end: JInt,
) -> JBoolean {
    jni_guard!("nativeSetSelection", JNI_FALSE, {
    let (session, target_generation, _, _, _, _) = snapshot();
    let ok = dispatch_ime(kairux::runtime::Event::ImeSetSelection {
        start_utf16: start.max(0) as usize,
        end_utf16: end.max(0) as usize,
        session,
        target_generation,
    });
    if ok { JNI_TRUE } else { JNI_FALSE }

    })
}


#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeBridge_nativeDeleteSurroundingText(
    _env: JNIEnv,
    _class: JClass,
    before_length: JInt,
    after_length: JInt,
) -> JBoolean {
    jni_guard!("nativeDeleteSurroundingText", JNI_FALSE, {
    let (session, target_generation, _, _, _, _) = snapshot();
    let ok = dispatch_ime(kairux::runtime::Event::ImeDeleteSurrounding {
        before_utf16: before_length.max(0) as usize,
        after_utf16: after_length.max(0) as usize,
        session,
        target_generation,
    });
    if ok { JNI_TRUE } else { JNI_FALSE }

    })
}


#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeBridge_nativeDeleteSurroundingTextInCodePoints(
    _env: JNIEnv,
    _class: JClass,
    before_length: JInt,
    after_length: JInt,
) -> JBoolean {
    jni_guard!("nativeDeleteSurroundingTextInCodePoints", JNI_FALSE, {
    let (session, target_generation, _, _, _, _) = snapshot();
    let ok = dispatch_ime(kairux::runtime::Event::ImeDeleteSurroundingCodePoints {
        before: before_length.max(0) as usize,
        after: after_length.max(0) as usize,
        session,
        target_generation,
    });
    if ok { JNI_TRUE } else { JNI_FALSE }

    })
}


#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeBridge_nativeSendKeyEvent(
    _env: JNIEnv,
    _class: JClass,
    action: JInt,
    key_code: JInt,
) -> JBoolean {
    jni_guard!("nativeSendKeyEvent", JNI_FALSE, {
    // Only simple DOWN/UP delete/enter actions; avoids a complex double path.
    let ok = with_state_mut(|state| {
        // KCP.01G: pre-surface (deferred runtime) key events
        // are consumed and dropped, never dispatched blindly.
        let send = |state: &mut HostState<crate::HostApp>,
                        event: kairux::runtime::Event|
         -> bool {
            let outcome = {
                let Some(runtime) = &mut state.runtime else {
                    return false;
                };
                runtime.dispatch(event)
            };
            match outcome {
                Ok(outcome) => {
                    state.after_outcome(outcome);
                    true
                }
                Err(_) => true,
            }
        };
        if action == 0 {
            // ACTION_DOWN
            match key_code {
                67 => send(
                    state,
                    kairux::runtime::Event::EditCommand(kairux::editing::EditCommand::Backspace),
                ),
                112 => send(
                    state,
                    kairux::runtime::Event::EditCommand(kairux::editing::EditCommand::Delete),
                ),
                66 => send(
                    state,
                    kairux::runtime::Event::EditCommand(kairux::editing::EditCommand::MoveEnd),
                ), // Enter: no-op visible, keep safe
                _ => false,
            }
        } else {
            false
        }
    })
    .unwrap_or(false);
    if ok { JNI_TRUE } else { JNI_FALSE }

    })
}


#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeBridge_nativeBackPressed(
    _env: JNIEnv,
    _class: JClass,
) -> JBoolean {
    jni_guard!("nativeBackPressed", JNI_FALSE, {
    // Phase 07D: system Back -> Event::BackRequested. The
    // Runtime outcome reports consumption (IME close, a
    // back binding, or on_back all rebuild/repaint); when
    // nothing consumed it, Java falls back to finishing
    // the activity.
    let consumed = with_state_mut(|state| {
        let outcome = {
            let Some(runtime) = &mut state.runtime else {
                return false;
            };
            runtime.dispatch(kairux::runtime::Event::BackRequested)
        };
        match outcome {
            Ok(outcome) => {
                let consumed = outcome.render_needed || outcome.rebuilt;
                state.after_outcome(outcome);
                consumed
            }
            Err(error) => {
                super::ffi::log_info(&format!("back dispatch failed: {error}"));
                false
            }
        }
    })
    .unwrap_or(false);
    if consumed { JNI_TRUE } else { JNI_FALSE }

    })
}


#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeBridge_nativeSetReducedMotion(
    _env: JNIEnv,
    _class: JClass,
    reduced: JBoolean,
) {
    jni_guard!("nativeSetReducedMotion", (), {
    // Phase 07G: host-reported reduced-motion preference
    // (read-only query in Java; animator scale == 0).
    let _ = with_state_mut(|state| {
        state.preferences.reduced_motion = Some(reduced != JNI_FALSE);
        state.apply_preferences();
        true
    });

    })
}


#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeBridge_nativeSetAccessibility(
    _env: JNIEnv,
    _class: JClass,
    enabled: JBoolean,
    touch_exploration: JBoolean,
) {
    jni_guard!("nativeSetAccessibility", (), {
        let _ = with_state_mut(|state| {
            state.preferences.accessibility = enabled != JNI_FALSE;
            state.preferences.touch_exploration = touch_exploration != JNI_FALSE;
            state.apply_preferences();
            true
        });
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeBridge_nativeSetAccessibilityFocus(
    _env: JNIEnv,
    _class: JClass,
    id: i64,
) {
    jni_guard!("nativeSetAccessibilityFocus", (), {
        let _ = with_state_mut(|state| {
            if let Some(runtime) = &mut state.runtime {
                let id = (id != 0).then_some(kairux::widgets::SemanticsId(id as u64));
                runtime.set_accessibility_focus(id);
                state.request_frame();
            }
            true
        });
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeBridge_nativeReportSystemDark(
    _env: JNIEnv,
    _class: JClass,
    dark: JBoolean,
) {
    // M07.1: host-reported system appearance (Android uiMode
    // night mask, forwarded by ImeActivity). Contained like
    // every other entry; no-op when no host state exists.
    jni_guard!("nativeReportSystemDark", (), {
        let _ = with_state_mut(|state| {
            state.preferences.dark = Some(dark != JNI_FALSE);
            state.apply_preferences();
            true
        });
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeBridge_nativeReportTextScale(
    _env: JNIEnv,
    _class: JClass,
    scale: f32,
) {
    // `Configuration.fontScale`, forwarded by ImeActivity.
    jni_guard!("nativeReportTextScale", (), {
        let _ = with_state_mut(|state| {
            state.preferences.text_scale = Some(scale);
            state.apply_preferences();
            log_info(&format!("system text scale: {scale}"));
            true
        });
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeBridge_nativeGetSemanticsSnapshot(
    env: JNIEnv,
    _class: JClass,
) -> JString {
    jni_guard!("nativeGetSemanticsSnapshot", ptr::null_mut(), {
    let encoded = with_state_mut(|state| {
        let origin = state.content_origin();
        state.runtime.as_ref().map_or_else(String::new, |runtime| {
            super::semantics::encode_semantics(runtime.semantics_tree(), runtime.viewport().density, origin)
        })
    })
    .unwrap_or_default();
    unsafe { new_jstring(env, &encoded) }

    })
}


#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeBridge_nativePerformSemanticsAction(
    env: JNIEnv,
    _class: JClass,
    id: i64,
    code: i32,
    text: JString,
    value: f32,
) -> JBoolean {
    jni_guard!("nativePerformSemanticsAction", JNI_FALSE, {
    use kairux::widgets::{SemanticsAction, SemanticsValue};
    let action = match code {
        1 => SemanticsAction::Activate,
        2 => SemanticsAction::Focus,
        3 => SemanticsAction::Toggle,
        4 => SemanticsAction::Increment,
        5 => SemanticsAction::Decrement,
        6 => SemanticsAction::SetValue(SemanticsValue::Text(unsafe { read_jstring(env, text) })),
        7 => SemanticsAction::SetValue(SemanticsValue::Number(f64::from(value))),
        8 => SemanticsAction::ScrollTo,
        9 => SemanticsAction::ScrollForward,
        10 => SemanticsAction::ScrollBackward,
        _ => return JNI_FALSE,
    };
    let ok = with_state_mut(|state| {
        let done = {
            let Some(runtime) = &mut state.runtime else {
                return false;
            };
            runtime.perform_semantics_action(kairux::widgets::SemanticsId(id as u64), action)
        };
        if done {
            state.after_outcome(kairux::runtime::EventOutcome::new(true, true));
        }
        done
    })
    .unwrap_or(false);
    if ok { JNI_TRUE } else { JNI_FALSE }

    })
}


#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeBridge_nativePerformEditorAction(
    _env: JNIEnv,
    _class: JClass,
    _action: JInt,
) -> JBoolean {
    JNI_FALSE
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_kairux_host_ImeBridge_nativeCloseConnection(
    _env: JNIEnv,
    _class: JClass,
) {
    // Do not release state; only a connection-close marker.
}
