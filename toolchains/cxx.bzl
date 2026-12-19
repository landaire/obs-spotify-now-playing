"""C/C++ tools of the host."""

load("@prelude//cxx:cxx_toolchain_types.bzl", "LinkerType")
load("@prelude//toolchains:cxx.bzl", "CxxToolsInfo")

def _host_cxx_tools_impl(ctx: AnalysisContext) -> list[Provider]:
    return [
        DefaultInfo(),
        CxxToolsInfo(
            compiler = "clang",
            compiler_type = "clang",
            cxx_compiler = "clang++",
            asm_compiler = "clang",
            asm_compiler_type = "clang",
            rc_compiler = None,
            cvtres_compiler = None,
            archiver = "ar",
            archiver_type = "gnu",
            linker = ctx.attrs.linker,
            linker_type = LinkerType("gnu"),
        ),
    ]

# The prelude's clang tools with another linker driver.
host_cxx_tools = rule(
    impl = _host_cxx_tools_impl,
    attrs = {
        "linker": attrs.string(),
    },
)
