#![no_std]
#![allow(non_camel_case_types)]
#![allow(non_upper_case_globals)]
#![allow(non_snake_case)]
#![allow(clippy::all)]

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod bindings {
    include!("bindings/aarch64_apple_darwin.rs");
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
compile_error!(
    "obs-sys has no bindings for this target. Generate them with \
     `obs-sys-generate --obs-source <obs-studio source> --target <rust triple> \
     --output crates/obs-sys/src/bindings/<triple with - replaced by _>.rs` \
     and add a matching cfg in crates/obs-sys/src/lib.rs."
);

mod version;

pub use bindings::*;
pub use version::LIBOBS_API_VER;
