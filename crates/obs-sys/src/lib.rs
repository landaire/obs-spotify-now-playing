#![no_std]
#![allow(non_camel_case_types)]
#![allow(non_upper_case_globals)]
#![allow(non_snake_case)]
#![allow(clippy::all)]

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod bindings {
    include!("bindings/aarch64_apple_darwin.rs");
}

#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
mod bindings {
    include!("bindings/x86_64_apple_darwin.rs");
}

#[cfg(all(target_os = "linux", target_env = "gnu", target_arch = "aarch64"))]
mod bindings {
    include!("bindings/aarch64_unknown_linux_gnu.rs");
}

#[cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]
mod bindings {
    include!("bindings/x86_64_unknown_linux_gnu.rs");
}

#[cfg(all(target_os = "windows", target_env = "msvc", target_arch = "x86_64"))]
mod bindings {
    include!("bindings/x86_64_pc_windows_msvc.rs");
}

#[cfg(not(any(
    all(target_os = "macos", any(target_arch = "aarch64", target_arch = "x86_64")),
    all(target_os = "linux", target_env = "gnu", any(target_arch = "aarch64", target_arch = "x86_64")),
    all(target_os = "windows", target_env = "msvc", target_arch = "x86_64"),
)))]
compile_error!(
    "obs-sys has no bindings for this target. Generate them with \
     `buck2 run //crates/obs-sys-generate:update` on the target \
     and add a matching cfg in crates/obs-sys/src/lib.rs."
);

mod version;

pub use bindings::*;
pub use version::LIBOBS_API_VER;
