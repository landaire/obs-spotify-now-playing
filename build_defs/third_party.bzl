"""Rules for third-party sources.

`cargo` holds the rules that the generated third-party/rust/BUCK calls.
They are the prelude's reindeer macros with two changes: a crate, its build
script run, and the C libraries of its fixups, are limited to the hosts
whose reindeer platform uses the crate, and archives define no test.
"""

load("@prelude//http_archive:http_archive.bzl", "http_archive_impl")
load("@prelude//rules.bzl", "clone_rule")
load("@prelude//rust:cargo_buildscript.bzl", _buildscript_run = "buildscript_run")
load("@prelude//rust:cargo_package.bzl", "apply_platform_attrs", _cargo = "cargo")

# Reindeer platforms in reindeer.toml, with the host OS and the
# config_setting of the host of each.
_PLATFORMS = {
    "linux-arm64": struct(os = "prelude//os:linux", host = "//platforms:linux-arm64"),
    "linux-x86_64": struct(os = "prelude//os:linux", host = "//platforms:linux-x86_64"),
    "macos-arm64": struct(os = "prelude//os:macos", host = "//platforms:macos-arm64"),
    "macos-x86_64": struct(os = "prelude//os:macos", host = "//platforms:macos-x86_64"),
    "windows-msvc": struct(os = "prelude//os:windows", host = "prelude//os:windows"),
}

def _hosts(platforms: list[str]) -> list[str]:
    """The config_settings matching the hosts of `platforms`.

    An OS whose every reindeer platform is listed is matched as a whole, so
    that a crate used on one OS gets a single setting.
    """
    hosts = []
    for os in sorted({_PLATFORMS[platform].os: None for platform in platforms}):
        of_os = [platform for platform in sorted(_PLATFORMS) if _PLATFORMS[platform].os == os]
        if all([platform in platforms for platform in of_os]):
            hosts.append(os)
        else:
            hosts.extend([_PLATFORMS[platform].host for platform in of_os if platform in platforms])
    return hosts

def _source_archive_impl(ctx: AnalysisContext) -> list[Provider]:
    # The prelude's http_archive also returns a test that only materializes
    # the archive, so `buck2 test //...` would report one per archive.
    return [p for p in http_archive_impl(ctx) if not isinstance(p, ExternalRunnerTestInfo)]

# A downloaded source archive, such as a crates.io crate.
source_archive = clone_rule("http_archive", impl_override = _source_archive_impl)

def _platform_gated(name: str, kwargs: dict) -> dict:
    """Limits a rule to the hosts in its `platform` attribute.

    reindeer.toml sets `platform_compatibility_on_all_targets`, so the
    attribute names every platform that uses the crate.
    """
    if "compatible_with" in kwargs:
        fail("{}: a fixup sets compatible_with; the reindeer platforms limit crates".format(name))
    platforms = kwargs.get("platform", {})
    for platform in platforms:
        if platform not in _PLATFORMS:
            fail("reindeer platform `{}` has no host in build_defs/third_party.bzl".format(platform))
    if len(platforms) == len(_PLATFORMS):
        return kwargs
    return kwargs | {"compatible_with": _hosts(list(platforms))}

def _rust_library(name: str, **kwargs):
    # Proc macros are not limited: the prelude wraps each in an alias that
    # takes no compatibility attributes, and an alias of a limited macro fails
    # analysis on other hosts. A macro that only another host uses is
    # outside the graph of //crates/... on this host.
    if not kwargs.get("proc_macro"):
        kwargs = _platform_gated(name, kwargs)
    _cargo.rust_library(name = name, **kwargs)

def _rust_binary(name: str, crate: str | None = None, **kwargs):
    # Build scripts run on the execution platform, which the prelude selects
    # per target platform; only the crates themselves are limited.
    if crate != "build_script_build":
        kwargs = _platform_gated(name, kwargs)
    _cargo.rust_binary(name = name, crate = crate, **kwargs)

def buildscript_run(name: str, **kwargs):
    """Runs a build script, on the hosts whose reindeer platforms use it.

    The prelude makes one build of the script per reindeer platform, each
    requiring all of `buildscript_compatible_with`. A script whose build
    dependencies only one OS uses, such as the openssl-sys script on Linux,
    cannot build for the others, so it is limited to that OS.
    """
    kwargs = _platform_gated(name, kwargs)
    hosts = kwargs.get("compatible_with", [])
    if len(hosts) == 1:
        kwargs["buildscript_compatible_with"] = hosts
    _buildscript_run(name = name, **kwargs)

def _cxx_library(name: str, **kwargs):
    kwargs = _platform_gated(name, kwargs)
    platform = kwargs.pop("platform", {})
    native.cxx_library(name = name, **apply_platform_attrs(platform, kwargs))

def _prebuilt_cxx_library(name: str, **kwargs):
    kwargs = _platform_gated(name, kwargs)
    platform = kwargs.pop("platform", {})
    native.prebuilt_cxx_library(name = name, **apply_platform_attrs(platform, kwargs))

cargo = struct(
    cxx_library = _cxx_library,
    http_archive = source_archive,
    prebuilt_cxx_library = _prebuilt_cxx_library,
    rust_binary = _rust_binary,
    rust_library = _rust_library,
)
