//! Android runtime discovery and HotSpot loading for Horizon Java Mod Mode.
//!
//! The host app provisions an Android OpenJDK 25 runtime in app-private storage.
//! This crate validates that runtime and, on Android, preloads its shared libraries
//! before resolving JNI_CreateJavaVM. It does not bundle a JRE or the game itself.

use std::fmt;
use std::path::{Path, PathBuf};

pub const REQUIRED_JAVA_MAJOR: u32 = 25;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeLayout {
    pub home: PathBuf,
    pub java_major: u32,
    pub jvm_library: PathBuf,
    pub native_library_dirs: Vec<PathBuf>,
    pub modules_file: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeError(pub String);

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RuntimeError {}

/// Parse JAVA_VERSION from a JDK/JRE release file, including legacy 1.8 formats.
pub fn parse_java_major(release_text: &str) -> Option<u32> {
    let value = release_text
        .lines()
        .find_map(|line| line.strip_prefix("JAVA_VERSION="))?
        .trim()
        .trim_matches('"');
    let parsed: u32 = value.split(['.', '+', '-', '_']).next()?.parse().ok()?;
    if parsed == 1 {
        value.split('.').nth(1)?.parse().ok()
    } else {
        Some(parsed)
    }
}

/// Find libjvm and native-library directories in JDK and Pojav/FCL Android JRE layouts.
/// Horizon Java Mod Mode for Minecraft 26.3 requires Java 25.
pub fn inspect_runtime(home: impl AsRef<Path>) -> Result<RuntimeLayout, RuntimeError> {
    let home = home.as_ref();
    if !home.is_dir() {
        return Err(RuntimeError(format!("Java runtime folder does not exist: {}", home.display())));
    }

    let release_path = home.join("release");
    let release = std::fs::read_to_string(&release_path)
        .map_err(|e| RuntimeError(format!("cannot read {}: {e}", release_path.display())))?;
    let java_major = parse_java_major(&release)
        .ok_or_else(|| RuntimeError(format!("{} has no valid JAVA_VERSION", release_path.display())))?;
    if java_major < REQUIRED_JAVA_MAJOR {
        return Err(RuntimeError(format!(
            "Java {java_major} found; Horizon Java Mod Mode requires Java {REQUIRED_JAVA_MAJOR}"
        )));
    }

    let arch = std::env::consts::ARCH;
    let candidates = [
        home.join("lib/server/libjvm.so"),
        home.join(format!("lib/{arch}/server/libjvm.so")),
        home.join("lib/aarch64/server/libjvm.so"),
        home.join("lib/arm64/server/libjvm.so"),
        home.join("jre/lib/server/libjvm.so"),
        home.join(format!("jre/lib/{arch}/server/libjvm.so")),
        home.join("jre/lib/aarch64/server/libjvm.so"),
        home.join("jre/lib/arm64/server/libjvm.so"),
    ];
    let jvm_library = candidates.iter().find(|p| p.is_file()).cloned().ok_or_else(|| {
        RuntimeError(format!(
            "no libjvm.so found under {} (checked JDK and Pojav/FCL layouts)",
            home.display()
        ))
    })?;

    let modules_file = [home.join("lib/modules"), home.join("jre/lib/modules")]
        .iter()
        .find(|p| p.is_file())
        .cloned()
        .ok_or_else(|| RuntimeError(format!("Java runtime has no lib/modules file: {}", home.display())))?;

    let mut native_library_dirs = Vec::new();
    for dir in [
        home.join("lib"), home.join("lib/server"),
        home.join(format!("lib/{arch}")), home.join(format!("lib/{arch}/server")),
        home.join("lib/aarch64"), home.join("lib/aarch64/server"),
        home.join("lib/arm64"), home.join("lib/arm64/server"),
        home.join("jre/lib"), home.join("jre/lib/server"),
        home.join(format!("jre/lib/{arch}")), home.join(format!("jre/lib/{arch}/server")),
        home.join("jre/lib/aarch64"), home.join("jre/lib/aarch64/server"),
        home.join("jre/lib/arm64"), home.join("jre/lib/arm64/server"),
    ] {
        if dir.is_dir() && !native_library_dirs.contains(&dir) {
            native_library_dirs.push(dir);
        }
    }

    Ok(RuntimeLayout { home: home.to_path_buf(), java_major, jvm_library, native_library_dirs, modules_file })
}

/// Find a shared library in the runtime's known native-library directories.
pub fn find_runtime_library(layout: &RuntimeLayout, file_name: &str) -> Option<PathBuf> {
    layout.native_library_dirs.iter()
        .map(|dir| dir.join(file_name))
        .find(|path| path.is_file())
}

/// First supported ABIs: Android ARM64 and x86_64. ARM64 is the primary Starling target.
pub fn validate_android_abi(abi: &str) -> Result<(), RuntimeError> {
    match abi {
        "arm64-v8a" | "x86_64" => Ok(()),
        other => Err(RuntimeError(format!(
            "Android Java Mod Mode does not support ABI {other}; supported: arm64-v8a, x86_64"
        ))),
    }
}

#[cfg(target_os = "android")]
mod android_loader {
    use super::{find_runtime_library, RuntimeError, RuntimeLayout};
    use std::ffi::{CStr, CString, c_char, c_void};
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, OnceLock};

    const RTLD_NOW: i32 = 2;
    const RTLD_GLOBAL: i32 = 0x100;
    const JNI_VERSION_1_8: i32 = 0x0001_0008;

    #[repr(C)]
    struct JavaVmOption {
        option_string: *mut c_char,
        extra_info: *mut c_void,
    }

    #[repr(C)]
    struct JavaVmInitArgs {
        version: i32,
        n_options: i32,
        options: *mut JavaVmOption,
        ignore_unrecognized: u8,
    }

    type CreateJavaVm = unsafe extern "system" fn(
        vm: *mut *mut c_void,
        env: *mut *mut c_void,
        args: *mut JavaVmInitArgs,
    ) -> i32;

    #[link(name = "dl")]
    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flags: i32) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dlerror() -> *const c_char;
    }

    static LIBRARY_HANDLES: OnceLock<Mutex<Vec<usize>>> = OnceLock::new();
    static JVM_CREATED: AtomicBool = AtomicBool::new(false);
    static JVM_CREATE_LOCK: Mutex<()> = Mutex::new(());

    fn linker_error() -> String {
        // SAFETY: dlerror returns null or a NUL-terminated thread-local string.
        let ptr = unsafe { dlerror() };
        if ptr.is_null() {
            "Android dynamic linker returned no detail".to_string()
        } else {
            // SAFETY: checked non-null above.
            unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned()
        }
    }

    fn preload(path: &Path) -> Result<usize, RuntimeError> {
        let encoded = CString::new(path.to_string_lossy().as_bytes())
            .map_err(|_| RuntimeError(format!("runtime path contains NUL: {}", path.display())))?;
        // SAFETY: absolute NUL-terminated path; the handle is retained for process lifetime.
        let handle = unsafe { dlopen(encoded.as_ptr(), RTLD_NOW | RTLD_GLOBAL) };
        if handle.is_null() {
            return Err(RuntimeError(format!("could not preload {}: {}", path.display(), linker_error())));
        }
        Ok(handle as usize)
    }

    fn preload_dependencies(layout: &RuntimeLayout) -> Result<usize, RuntimeError> {
        // Android's linker is not desktop LD_LIBRARY_PATH. Preload runtime dependencies into
        // the global namespace in the order used by Android Java launchers. Optional libraries
        // are skipped if the chosen headless JRE does not ship them.
        let ordered = [
            "libc++_shared.so", "libjli.so", "libjvm.so", "libverify.so",
            "libjava.so", "libnet.so", "libnio.so", "libzip.so", "libjimage.so",
            "libawt.so", "libawt_headless.so", "libfreetype.so", "libfontmanager.so",
            "libmanagement.so",
        ];
        let mut handles = Vec::new();
        let mut jvm_handle = None;
        for name in ordered {
            if name == "libjvm.so" {
                let loaded = preload(&layout.jvm_library)?;
                jvm_handle = Some(loaded);
                handles.push(loaded);
            } else if let Some(path) = find_runtime_library(layout, name) {
                handles.push(preload(&path)?);
            }
        }
        let jvm_handle = jvm_handle.ok_or_else(|| RuntimeError("libjvm.so was not loaded".into()))?;
        LIBRARY_HANDLES.get_or_init(|| Mutex::new(Vec::new()))
            .lock().unwrap_or_else(|p| p.into_inner()).extend(handles);
        Ok(jvm_handle)
    }

    /// Create the single Android HotSpot VM in this process.
    ///
    /// # Safety
    /// Call once during game startup, before spawning bridge worker threads. The app must
    /// provide a trusted Android OpenJDK runtime matching the process ABI.
    pub unsafe fn create_android_vm(
        layout: &RuntimeLayout,
        options: &[String],
    ) -> Result<(*mut c_void, *mut c_void), RuntimeError> {
        let _guard = JVM_CREATE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        if JVM_CREATED.load(Ordering::Acquire) {
            return Err(RuntimeError("an Android HotSpot VM already exists in this process".into()));
        }

        let handle = preload_dependencies(layout)?;
        let symbol = CString::new("JNI_CreateJavaVM").expect("static symbol has no NUL");
        // SAFETY: handle is a live libjvm handle retained above.
        let address = unsafe { dlsym(handle as *mut c_void, symbol.as_ptr()) };
        if address.is_null() {
            return Err(RuntimeError(format!("libjvm.so has no JNI_CreateJavaVM: {}", linker_error())));
        }
        // SAFETY: JNI Invocation API defines this function signature.
        let create: CreateJavaVm = unsafe { std::mem::transmute(address) };

        let mut strings = Vec::with_capacity(options.len() + 1);
        strings.push(CString::new(format!("-Djava.home={}", layout.home.display()))
            .map_err(|_| RuntimeError("Java home path contains NUL".into()))?);
        for option in options {
            strings.push(CString::new(option.as_str())
                .map_err(|_| RuntimeError("JVM option contains NUL".into()))?);
        }
        let mut raw_options: Vec<JavaVmOption> = strings.iter_mut()
            .map(|s| JavaVmOption {
                option_string: s.as_ptr() as *mut c_char,
                extra_info: std::ptr::null_mut(),
            })
            .collect();
        let mut args = JavaVmInitArgs {
            version: JNI_VERSION_1_8,
            n_options: raw_options.len() as i32,
            options: raw_options.as_mut_ptr(),
            ignore_unrecognized: 1,
        };
        let mut vm = std::ptr::null_mut();
        let mut env = std::ptr::null_mut();
        // SAFETY: all options outlive JNI_CreateJavaVM and output pointers are valid.
        let status = unsafe { create(&mut vm, &mut env, &mut args) };
        if status != 0 || vm.is_null() || env.is_null() {
            return Err(RuntimeError(format!("JNI_CreateJavaVM failed with status {status}")));
        }
        JVM_CREATED.store(true, Ordering::Release);
        Ok((vm, env))
    }
}

#[cfg(target_os = "android")]
pub use android_loader::create_android_vm;

#[cfg(not(target_os = "android"))]
pub unsafe fn create_android_vm(
    _layout: &RuntimeLayout,
    _options: &[String],
) -> Result<(*mut std::ffi::c_void, *mut std::ffi::c_void), RuntimeError> {
    Err(RuntimeError("create_android_vm can only run on Android".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn temp_dir() -> PathBuf {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("android-jvm-loader-{}-{id}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_java_release_versions() {
        assert_eq!(parse_java_major("JAVA_VERSION=\"25.0.1\"\n"), Some(25));
        assert_eq!(parse_java_major("JAVA_VERSION=\"21.0.8+9\""), Some(21));
        assert_eq!(parse_java_major("JAVA_VERSION=\"1.8.0_402\""), Some(8));
        assert_eq!(parse_java_major("IMPLEMENTOR=Example\n"), None);
    }

    #[test]
    fn recognizes_modern_jdk_layout() {
        let home = temp_dir();
        std::fs::write(home.join("release"), "JAVA_VERSION=\"25.0.1\"\n").unwrap();
        std::fs::create_dir_all(home.join("lib/server")).unwrap();
        std::fs::write(home.join("lib/server/libjvm.so"), b"fake").unwrap();
        std::fs::write(home.join("lib/modules"), b"fake").unwrap();
        let layout = inspect_runtime(&home).unwrap();
        assert_eq!(layout.java_major, 25);
        assert_eq!(layout.jvm_library, home.join("lib/server/libjvm.so"));
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn recognizes_pojav_fcl_android_layout() {
        let home = temp_dir();
        std::fs::write(home.join("release"), "JAVA_VERSION=\"25.0.0\"\n").unwrap();
        std::fs::create_dir_all(home.join("jre/lib/aarch64/server")).unwrap();
        std::fs::write(home.join("jre/lib/aarch64/server/libjvm.so"), b"fake").unwrap();
        std::fs::write(home.join("jre/lib/modules"), b"fake").unwrap();
        let layout = inspect_runtime(&home).unwrap();
        assert_eq!(layout.jvm_library, home.join("jre/lib/aarch64/server/libjvm.so"));
        assert!(layout.native_library_dirs.contains(&home.join("jre/lib/aarch64/server")));
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn rejects_java_below_25() {
        let home = temp_dir();
        std::fs::write(home.join("release"), "JAVA_VERSION=\"21.0.8\"\n").unwrap();
        assert!(inspect_runtime(&home).unwrap_err().to_string().contains("requires Java 25"));
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn rejects_unsupported_abis() {
        assert!(validate_android_abi("arm64-v8a").is_ok());
        assert!(validate_android_abi("x86_64").is_ok());
        assert!(validate_android_abi("armeabi-v7a").is_err());
    }
}
