"""Rules for the OBS plugin bundle and the libobs bindings."""

load("@prelude//decls:toolchains_common.bzl", "toolchains_common")
load("@prelude//python_bootstrap:python_bootstrap.bzl", "PythonBootstrapToolchainInfo")

def _info_plist(name: str, identifier: str, version: str) -> str:
    return """<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleExecutable</key>
    <string>{name}</string>
    <key>CFBundleIdentifier</key>
    <string>{identifier}</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>{name}</string>
    <key>CFBundlePackageType</key>
    <string>BNDL</string>
    <key>CFBundleShortVersionString</key>
    <string>{version}</string>
    <key>CFBundleVersion</key>
    <string>{version}</string>
    <key>LSMinimumSystemVersion</key>
    <string>12.0</string>
</dict>
</plist>
""".format(name = name, identifier = identifier, version = version)

def _obs_plugin_bundle_impl(ctx: AnalysisContext) -> list[Provider]:
    name = ctx.attrs.plugin_name
    plist = ctx.actions.write(
        "Info.plist",
        _info_plist(name, ctx.attrs.bundle_identifier, ctx.attrs.version),
    )
    contents = {
        "Contents/Info.plist": plist,
        "Contents/MacOS/" + name: ctx.attrs.library[DefaultInfo].default_outputs[0],
    }
    for path, source in ctx.attrs.resources.items():
        contents["Contents/Resources/" + path] = source
    bundle = ctx.actions.copied_dir(name + ".plugin", contents)
    return [DefaultInfo(default_output = bundle)]

# A macOS plugin bundle as OBS Studio loads it from its plugins directory:
# the module in Contents/MacOS and its data files in Contents/Resources.
obs_plugin_bundle = rule(
    impl = _obs_plugin_bundle_impl,
    attrs = {
        "bundle_identifier": attrs.string(),
        # The shared library that OBS loads as the module.
        "library": attrs.dep(),
        "plugin_name": attrs.string(),
        # Paths below Contents/Resources to files.
        "resources": attrs.dict(attrs.string(), attrs.source(), default = {}),
        "version": attrs.string(),
    },
)

def _python_script_impl(ctx: AnalysisContext) -> list[Provider]:
    args = cmd_args(
        ctx.attrs._python_bootstrap_toolchain[PythonBootstrapToolchainInfo].interpreter,
        ctx.attrs.script,
        ctx.attrs.args,
    )
    return [DefaultInfo(), RunInfo(args = args)]

# Runs a Python script of this repository with the downloaded CPython, for
# `buck2 run`. `$(location)` and `$(exe)` arguments become absolute paths.
python_script = rule(
    impl = _python_script_impl,
    attrs = {
        "args": attrs.list(attrs.arg(), default = []),
        "script": attrs.source(),
        "_python_bootstrap_toolchain": toolchains_common.python_bootstrap(),
    },
)
