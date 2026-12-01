use anyhow::{Context, Result, bail, ensure};
use libloading::os::unix::{Library, RTLD_LOCAL, RTLD_NOW};
use std::{
    ffi::{CStr, CString, c_char, c_uint},
    mem::size_of,
    ptr::NonNull,
    slice,
};

enum CompilerHandle {}
enum OptionsHandle {}
enum ResultHandle {}

#[repr(u32)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ShaderKind {
    Vertex = 0,
    Fragment = 1,
}

const TARGET_OPENGL: c_uint = 1;
const OPENGL_4_5: u32 = 450;

type Compile = unsafe extern "C" fn(
    *mut CompilerHandle,
    *const c_char,
    usize,
    c_uint,
    *const c_char,
    *const c_char,
    *mut OptionsHandle,
) -> *mut ResultHandle;

struct Api {
    compiler_initialize: unsafe extern "C" fn() -> *mut CompilerHandle,
    compiler_release: unsafe extern "C" fn(*mut CompilerHandle),
    options_initialize: unsafe extern "C" fn() -> *mut OptionsHandle,
    options_release: unsafe extern "C" fn(*mut OptionsHandle),
    set_target_env: unsafe extern "C" fn(*mut OptionsHandle, c_uint, u32),
    set_auto_bind_uniforms: unsafe extern "C" fn(*mut OptionsHandle, bool),
    set_auto_map_locations: unsafe extern "C" fn(*mut OptionsHandle, bool),
    preprocess: Compile,
    compile: Compile,
    result_status: unsafe extern "C" fn(*mut ResultHandle) -> c_uint,
    result_error_message: unsafe extern "C" fn(*mut ResultHandle) -> *const c_char,
    result_bytes: unsafe extern "C" fn(*mut ResultHandle) -> *const c_char,
    result_length: unsafe extern "C" fn(*mut ResultHandle) -> usize,
    result_release: unsafe extern "C" fn(*mut ResultHandle),
    _library: Library,
}

impl Api {
    fn load() -> Result<Self> {
        let mut errors = Vec::new();
        for name in [
            "libshaderc_shared.so.1",
            "libshaderc_shared.so",
            "libshaderc.so.1",
            "libshaderc.so",
        ] {
            match Self::open(name) {
                Ok(api) => return Ok(api),
                Err(error) => errors.push(format!("{name}: {error}")),
            }
        }
        bail!("could not load shaderc\n{}", errors.join("\n"))
    }

    fn open(name: &str) -> Result<Self> {
        // SAFETY: These symbols match shaderc/shaderc.h. The API owns the library.
        unsafe {
            let library = Library::open(Some(name), RTLD_LOCAL | RTLD_NOW)?;
            macro_rules! symbol {
                ($name:literal) => {
                    *library.get(concat!("shaderc_", $name, "\0").as_bytes())?
                };
            }
            Ok(Self {
                compiler_initialize: symbol!("compiler_initialize"),
                compiler_release: symbol!("compiler_release"),
                options_initialize: symbol!("compile_options_initialize"),
                options_release: symbol!("compile_options_release"),
                set_target_env: symbol!("compile_options_set_target_env"),
                set_auto_bind_uniforms: symbol!("compile_options_set_auto_bind_uniforms"),
                set_auto_map_locations: symbol!("compile_options_set_auto_map_locations"),
                preprocess: symbol!("compile_into_preprocessed_text"),
                compile: symbol!("compile_into_spv"),
                result_status: symbol!("result_get_compilation_status"),
                result_error_message: symbol!("result_get_error_message"),
                result_bytes: symbol!("result_get_bytes"),
                result_length: symbol!("result_get_length"),
                result_release: symbol!("result_release"),
                _library: library,
            })
        }
    }
}

pub(super) struct Compiler {
    api: Api,
    raw: NonNull<CompilerHandle>,
}

impl Compiler {
    pub(super) fn new() -> Result<Self> {
        let api = Api::load()?;
        let raw = NonNull::new(unsafe { (api.compiler_initialize)() })
            .context("failed to create a shaderc compiler")?;
        Ok(Self { api, raw })
    }

    pub(super) fn opengl(&self) -> Result<Compilation<'_>> {
        let raw = NonNull::new(unsafe { (self.api.options_initialize)() })
            .context("failed to create shaderc compilation options")?;
        unsafe {
            (self.api.set_target_env)(raw.as_ptr(), TARGET_OPENGL, OPENGL_4_5);
            (self.api.set_auto_bind_uniforms)(raw.as_ptr(), true);
            (self.api.set_auto_map_locations)(raw.as_ptr(), true);
        }
        Ok(Compilation {
            compiler: self,
            options: raw,
        })
    }
}

impl Drop for Compiler {
    fn drop(&mut self) {
        unsafe { (self.api.compiler_release)(self.raw.as_ptr()) }
    }
}

pub(super) struct Compilation<'a> {
    compiler: &'a Compiler,
    options: NonNull<OptionsHandle>,
}

impl Compilation<'_> {
    pub(super) fn preprocess(&self, source: &str) -> Result<String> {
        // shaderc's preprocessing wrapper always passes the vertex stage.
        let result = self.run(self.compiler.api.preprocess, source, ShaderKind::Vertex)?;
        // SAFETY: Preprocessing returns NUL-terminated text owned by the result.
        let text = unsafe { CStr::from_ptr((result.api.result_bytes)(result.raw.as_ptr())) };
        Ok(text
            .to_str()
            .context("invalid shaderc preprocessor output")?
            .to_owned())
    }

    pub(super) fn compile(&self, source: &str, stage: ShaderKind) -> Result<Artifact<'_>> {
        self.run(self.compiler.api.compile, source, stage)
    }

    fn run(&self, compile: Compile, source: &str, stage: ShaderKind) -> Result<Artifact<'_>> {
        let api = &self.compiler.api;
        let source = CString::new(source).context("shader source contains NUL")?;
        let raw = unsafe {
            compile(
                self.compiler.raw.as_ptr(),
                source.as_ptr(),
                source.as_bytes().len(),
                stage as c_uint,
                c"we.glsl".as_ptr(),
                c"main".as_ptr(),
                self.options.as_ptr(),
            )
        };
        let raw = NonNull::new(raw).context("shaderc returned a null compilation result")?;
        let result = Artifact { api, raw };
        result.check()?;
        Ok(result)
    }
}

impl Drop for Compilation<'_> {
    fn drop(&mut self) {
        unsafe { (self.compiler.api.options_release)(self.options.as_ptr()) }
    }
}

pub(super) struct Artifact<'a> {
    api: &'a Api,
    raw: NonNull<ResultHandle>,
}

impl Artifact<'_> {
    fn check(&self) -> Result<()> {
        let raw = self.raw.as_ptr();
        let status = unsafe { (self.api.result_status)(raw) };
        if status == 0 {
            return Ok(());
        }

        // SAFETY: The error string is NUL-terminated and lives as long as the result.
        let message = unsafe { CStr::from_ptr((self.api.result_error_message)(raw)) };
        bail!(
            "shaderc compilation failed (status {status})\n{}",
            message.to_string_lossy()
        );
    }

    pub(super) fn as_binary(&self) -> Result<&[u32]> {
        let length = unsafe { (self.api.result_length)(self.raw.as_ptr()) };
        ensure!(
            length.is_multiple_of(size_of::<u32>()),
            "invalid shaderc SPIR-V length"
        );
        if length == 0 {
            return Ok(&[]);
        }
        // SAFETY: A SPIR-V result owns this many bytes and guarantees u32 alignment.
        let bytes = unsafe { (self.api.result_bytes)(self.raw.as_ptr()) };
        Ok(unsafe { slice::from_raw_parts(bytes.cast(), length / size_of::<u32>()) })
    }
}

impl Drop for Artifact<'_> {
    fn drop(&mut self) {
        unsafe { (self.api.result_release)(self.raw.as_ptr()) }
    }
}
