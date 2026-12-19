"""C/C++ tools of the host."""

load("@prelude//cxx:cxx_toolchain_types.bzl", "LinkerType")
load("@prelude//toolchains:cxx.bzl", "CxxToolsInfo")

def _host_gcc_tools_impl(_ctx: AnalysisContext) -> list[Provider]:
    return [
        DefaultInfo(),
        CxxToolsInfo(
            compiler = "gcc",
            compiler_type = "gcc",
            cxx_compiler = "g++",
            asm_compiler = "gcc",
            asm_compiler_type = "gcc",
            rc_compiler = None,
            cvtres_compiler = None,
            archiver = "ar",
            archiver_type = "gnu",
            # The prelude adds `-fuse-ld=lld` for any other linker driver.
            linker = "g++",
            linker_type = LinkerType("gnu"),
        ),
    ]

# GCC from PATH, linking with the system linker.
host_gcc_tools = rule(
    impl = _host_gcc_tools_impl,
    attrs = {},
)
