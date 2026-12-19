"""Rust toolchain built from the archives pinned in rust_release.bzl."""

load("@prelude//decls:toolchains_common.bzl", "toolchains_common")
load("@prelude//python_bootstrap:python_bootstrap.bzl", "PythonBootstrapToolchainInfo")
load("@prelude//rust:rust_toolchain.bzl", "PanicRuntime", "RustToolchainInfo")
load(":rust_release.bzl", "RUST_HOSTS")

# The components of the toolchain: rustc and rustdoc, the host standard
# library, clippy-driver and rustfmt.
RUST_TOOLCHAIN_COMPONENTS = ["rustc", "rust-std", "clippy-preview", "rustfmt-preview"]

RustReleaseInfo = provider(fields = {
    # The component archives in one directory, laid out like a rustup
    # toolchain.
    "sysroot": provider_field(Artifact),
    "executable_suffix": provider_field(str),
    "host_triple": provider_field(str),
})

def select_host(hosts: dict, field: typing.Callable) -> Select:
    """Selects `field(host)` for the configured host."""
    return select({
        "prelude//os:" + os_name: select({
            "prelude//cpu:" + cpu: field(host)
            for cpu, host in cpus.items()
        })
        for os_name, cpus in hosts.items()
    })

def _rust_release_archives(name: str, components: list[str], hosts: dict) -> list[str]:
    """Declares an `http_file` per component and returns their labels."""
    labels = []
    for component in components:
        archive = "{}-{}-archive".format(name, component)
        native.http_file(
            name = archive,
            urls = [select_host(hosts, lambda host: host["archives"][component]["url"])],
            sha256 = select_host(hosts, lambda host: host["archives"][component]["sha256"]),
            out = "{}.tar.xz".format(component),
        )
        labels.append(":" + archive)
    return labels

def _rust_release_impl(ctx: AnalysisContext) -> list[Provider]:
    sysroot = ctx.actions.declare_output("sysroot", dir = True)
    ctx.actions.run(
        cmd_args(
            ctx.attrs._python_bootstrap_toolchain[PythonBootstrapToolchainInfo].interpreter,
            ctx.attrs._assembler,
            sysroot.as_output(),
            [archive[DefaultInfo].default_outputs[0] for archive in ctx.attrs.archives],
        ),
        category = "rust_sysroot",
    )
    return [
        DefaultInfo(default_output = sysroot),
        RustReleaseInfo(
            sysroot = sysroot,
            executable_suffix = ctx.attrs.executable_suffix,
            host_triple = ctx.attrs.host_triple,
        ),
    ]

# The host toolchain merged from the release archives. Toolchains reach it
# through `attrs.exec_dep`, so it is configured once for the execution
# platform and its selects describe the host.
_rust_release = rule(
    impl = _rust_release_impl,
    attrs = {
        "archives": attrs.list(attrs.dep()),
        "executable_suffix": attrs.string(),
        "host_triple": attrs.string(),
        "_assembler": attrs.source(default = "toolchains//:assemble_rust_sysroot.py"),
        "_python_bootstrap_toolchain": toolchains_common.python_bootstrap(),
    },
)

def rust_release(
        name: str,
        components: list[str] = RUST_TOOLCHAIN_COMPONENTS,
        hosts: dict = RUST_HOSTS,
        visibility: list[str] = []):
    """Installs `components` of the host's entry in `hosts` into one directory.

    `hosts` has the layout of RUST_HOSTS in rust_release.bzl.
    """
    _rust_release(
        name = name,
        archives = _rust_release_archives(name, components, hosts),
        executable_suffix = select({
            "DEFAULT": "",
            "prelude//os:windows": ".exe",
        }),
        host_triple = select_host(hosts, lambda host: host["triple"]),
        visibility = visibility,
    )

def _release_tool_impl(ctx: AnalysisContext) -> list[Provider]:
    release = ctx.attrs.release[RustReleaseInfo]
    path = ctx.attrs.path.format(host_triple = release.host_triple)
    return [
        DefaultInfo(),
        RunInfo(args = cmd_args(
            cmd_args(release.sysroot, format = "{}/" + path + release.executable_suffix),
            ctx.attrs.args,
        )),
    ]

# An executable of a rust_release, to run from rules or with `buck2 run`.
release_tool = rule(
    impl = _release_tool_impl,
    attrs = {
        # Arguments before those of the caller.
        "args": attrs.list(attrs.string(), default = []),
        # Relative to the release directory, without the executable suffix;
        # `{host_triple}` stands for the release's host triple.
        "path": attrs.string(),
        "release": attrs.exec_dep(providers = [RustReleaseInfo]),
    },
)

def _rust_release_toolchain_impl(ctx: AnalysisContext) -> list[Provider]:
    release = ctx.attrs.release[RustReleaseInfo]

    def tool(name):
        return RunInfo(args = cmd_args(release.sysroot, format = "{}/bin/" + name + release.executable_suffix))

    return [
        DefaultInfo(),
        RustToolchainInfo(
            clippy_driver = tool("clippy-driver"),
            compiler = tool("rustc"),
            default_edition = ctx.attrs.default_edition,
            panic_runtime = PanicRuntime("unwind"),
            rustc_binary_flags = ctx.attrs.rustc_binary_flags,
            rustc_env = ctx.attrs.env,
            rustc_flags = ctx.attrs.rustc_flags,
            rustc_target_triple = release.host_triple,
            rustdoc = tool("rustdoc"),
            rustdoc_env = ctx.attrs.env,
            rustdoc_flags = ctx.attrs.rustdoc_flags,
        ),
    ]

rust_release_toolchain = rule(
    impl = _rust_release_toolchain_impl,
    attrs = {
        "default_edition": attrs.option(attrs.string(), default = None),
        # Environment of rustc and rustdoc. The prelude runs them with only a
        # few variables of the Buck2 daemon's environment.
        "env": attrs.dict(attrs.string(), attrs.string(), default = {}),
        # The execution platform's release. Buck2 builds only for the host it
        # runs on, so its standard library also serves the target platform.
        "release": attrs.exec_dep(providers = [RustReleaseInfo]),
        # Also passed to tests and build scripts, which the prelude builds as
        # binaries.
        "rustc_binary_flags": attrs.list(attrs.arg(), default = []),
        "rustc_flags": attrs.list(attrs.arg(), default = []),
        "rustdoc_flags": attrs.list(attrs.arg(), default = []),
    },
    is_toolchain_rule = True,
)
