"""Rules for the workspace crates, mirroring their Cargo.toml files.

The Rust rules cannot read Cargo.toml, so each crate's BUCK file repeats
its package name, targets and dependencies.
"""

load("@toolchains//:rust.bzl", "select_host")
load("@toolchains//:rust_release.bzl", "RUST_HOSTS")
load("//build_defs:rust_test.bzl", "rust_test")

# [workspace.package] version in Cargo.toml.
WORKSPACE_VERSION = "0.1.0"

# The OBS Studio application whose libobs framework tests link and load.
OBS_APP_PATH = read_root_config("obs", "app_path") or fail("obs.app_path is not set in .buckconfig")

# Links libobs from OBS_APP_PATH, for executables that call into libobs.
LIBOBS_LINK_FLAGS = select({
    "prelude//os:macos": [
        "-Clink-arg=-F{}/Contents/Frameworks".format(OBS_APP_PATH),
        "-Clink-arg=-framework",
        "-Clink-arg=libobs",
        "-Clink-arg=-Wl,-rpath,{}/Contents/Frameworks".format(OBS_APP_PATH),
    ],
    "DEFAULT": [],
})

# Tests that need an OBS Studio installation carry this label, so that
# `buck2 test //... --exclude requires_obs` skips them. They link libobs
# from OBS_APP_PATH, so they build only on macOS.
REQUIRES_OBS = "requires_obs"

def rust_target_triple() -> Select:
    """The Rust target triple of the configured platform."""
    return select_host(RUST_HOSTS, lambda host: host["triple"])

# Cargo applies [profile.release] lto = "thin" to final artifacts only.
# rustc_binary_flags of the toolchain would also reach build scripts.
LTO_FLAGS = select({
    "toolchains//:mode[release]": ["-Clto=thin"],
    "DEFAULT": [],
})

def _crate_name(package: str) -> str:
    return package.replace("-", "_")

def _manifest_dir() -> str:
    """The absolute path of the crate's source directory, as under Cargo.

    Tests read fixtures through env!("CARGO_MANIFEST_DIR"), some of them in
    other crates, so it names the source tree rather than Buck2's copy of
    the srcs. The prelude makes `$(location)` of a source absolute in env.
    """
    src = "_cargo_src_dir"
    if not native.rule_exists(src):
        native.export_file(
            name = src,
            src = "src",
            mode = "reference",
            visibility = [],
        )
    return "$(location :{})/..".format(src)

def _cargo_env(crate: str, package: str, version: str) -> dict[str, str]:
    core, _, pre = version.partition("-")
    major, minor, patch = core.split(".")
    return {
        "CARGO_CRATE_NAME": crate,
        "CARGO_MANIFEST_DIR": _manifest_dir(),
        "CARGO_PKG_NAME": package,
        "CARGO_PKG_VERSION": version,
        "CARGO_PKG_VERSION_MAJOR": major,
        "CARGO_PKG_VERSION_MINOR": minor,
        "CARGO_PKG_VERSION_PATCH": patch,
        "CARGO_PKG_VERSION_PRE": pre,
    }

def _test(
        name: str,
        crate: str,
        crate_root: str,
        package: str,
        version: str,
        srcs: list[str],
        deps: list[str],
        rustc_flags: list | Select,
        run_env: dict[str, str],
        labels: list[str]):
    rust_test(
        name = name,
        srcs = srcs,
        crate = crate,
        crate_root = crate_root,
        env = _cargo_env(crate, package, version),
        # Tests run from the project root. insta otherwise runs `cargo
        # metadata` to find the root that its snapshot paths are relative to.
        run_env = {
            "CARGO_MANIFEST_DIR": native.package_name(),
            "INSTA_WORKSPACE_ROOT": ".",
        } | run_env,
        rustc_flags = rustc_flags,
        labels = labels,
        target_compatible_with = ["prelude//os:macos"] if REQUIRES_OBS in labels else [],
        visibility = ["PUBLIC"],
        deps = deps,
    )

def _integration_tests(package: str, version: str, deps: list[str], rustc_flags: list | Select, run_env: dict[str, str], labels: list[str]):
    """One test target per file directly under tests/, as Cargo builds them."""
    for path in glob(["tests/*.rs"]):
        stem = path.removeprefix("tests/").removesuffix(".rs")
        _test(
            name = "test-" + stem,
            crate = stem,
            crate_root = path,
            package = package,
            version = version,
            srcs = glob(["tests/**/*.rs"]),
            deps = deps,
            rustc_flags = rustc_flags,
            run_env = run_env,
            labels = labels,
        )

def workspace_library(
        package: str,
        version: str = WORKSPACE_VERSION,
        deps: list[str] = [],
        test_deps: list[str] = [],
        rustc_flags: list | Select = [],
        test_rustc_flags: list | Select = [],
        test_run_env: dict[str, str] = {},
        test_labels: list[str] = [],
        data: list[str] = [],
        visibility: list[str] = ["PUBLIC"]):
    """A library crate (src/lib.rs) named after its package.

    Declares `:<package>`, `:unittest` for the tests in src, and
    `:test-<name>` for each tests/<name>.rs. `test_deps` are Cargo's
    [dev-dependencies]. `rustc_flags` apply to the library only. `data`
    lists files the sources read with `include_bytes!`.
    """
    crate = _crate_name(package)
    srcs = glob(["src/**/*.rs"]) + data

    # The cargo wrappers of the prelude are for third-party crates and cap
    # lints, so first-party crates use the native rules.
    native.rust_library(
        name = package,
        srcs = srcs,
        crate = crate,
        crate_root = "src/lib.rs",
        doctests = False,
        env = _cargo_env(crate, package, version),
        rustc_flags = rustc_flags,
        visibility = visibility,
        deps = deps,
    )

    _test(
        name = "unittest",
        crate = crate,
        crate_root = "src/lib.rs",
        package = package,
        version = version,
        srcs = srcs,
        deps = deps + test_deps,
        rustc_flags = test_rustc_flags,
        run_env = test_run_env,
        labels = test_labels,
    )

    _integration_tests(
        package = package,
        version = version,
        deps = [":" + package] + deps + test_deps,
        rustc_flags = test_rustc_flags,
        run_env = test_run_env,
        labels = test_labels,
    )

def workspace_binary(
        package: str,
        name: str | None = None,
        crate_root: str = "src/main.rs",
        version: str = WORKSPACE_VERSION,
        deps: list[str] = [],
        test_deps: list[str] = [],
        visibility: list[str] = ["PUBLIC"]):
    """A binary crate. `name` is the [[bin]] name, by default the package.

    Declares `:<name>` and `:unittest` for the tests in its sources.
    """
    if name == None:
        name = package
    crate = _crate_name(name)
    srcs = glob(["src/**/*.rs"])

    native.rust_binary(
        name = name,
        srcs = srcs,
        crate = crate,
        crate_root = crate_root,
        env = _cargo_env(crate, package, version),
        rustc_flags = LTO_FLAGS,
        visibility = visibility,
        deps = deps,
    )

    _test(
        name = "unittest",
        crate = crate,
        crate_root = crate_root,
        package = package,
        version = version,
        srcs = srcs,
        deps = deps + test_deps,
        rustc_flags = [],
        run_env = {},
        labels = [],
    )

def workspace_package_binary(
        name: str,
        package: str,
        crate_root: str,
        version: str = WORKSPACE_VERSION,
        deps: list[str] = [],
        rustc_flags: list | Select = [],
        run_env: dict[str, str] = {},
        visibility: list[str] = ["PUBLIC"]):
    """A [[bin]] of a library crate, built from `crate_root` alone.

    `deps` should include the crate's library. With `run_env`, `:<name>`
    runs the binary `:<name>-binary` with that environment for `buck2 run`.
    """
    crate = _crate_name(name)
    binary = name + "-binary" if run_env else name

    native.rust_binary(
        name = binary,
        # A glob keeps the package loadable before the source exists.
        srcs = glob([crate_root]),
        crate = crate,
        crate_root = crate_root,
        env = _cargo_env(crate, package, version),
        rustc_flags = LTO_FLAGS + rustc_flags,
        visibility = visibility,
        deps = deps,
    )

    if run_env:
        native.command_alias(
            name = name,
            exe = ":" + binary,
            env = run_env,
            visibility = visibility,
        )
