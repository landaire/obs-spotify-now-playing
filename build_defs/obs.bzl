"""Rules for the OBS plugin package and the libobs bindings."""

load("@prelude//decls:toolchains_common.bzl", "toolchains_common")
load("@prelude//os_lookup:defs.bzl", "Os", "OsLookup")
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

def _obs_plugin_impl(ctx: AnalysisContext) -> list[Provider]:
    name = ctx.attrs.plugin_name
    library = ctx.attrs.library[DefaultInfo].default_outputs[0]
    os = ctx.attrs._target_os_type[OsLookup].os
    if os == Os("macos"):
        plist = ctx.actions.write(
            "Info.plist",
            _info_plist(name, ctx.attrs.bundle_identifier, ctx.attrs.version),
        )
        contents = {
            "Contents/Info.plist": plist,
            "Contents/MacOS/" + name: library,
        }
        data_dir = "Contents/Resources/"
        package_name = name + ".plugin"
    else:
        suffix = ".dll" if os == Os("windows") else ".so"
        contents = {"bin/64bit/" + name + suffix: library}
        data_dir = "data/"
        package_name = name
    for path, source in ctx.attrs.resources.items():
        contents[data_dir + path] = source
    package = ctx.actions.copied_dir(package_name, contents)
    return [DefaultInfo(default_output = package)]

# A plugin as OBS Studio loads it from its plugins directory.
# On macOS this is a bundle, `<name>.plugin`, with the module in
# Contents/MacOS and data files in Contents/Resources. On Linux and Windows
# it is a folder, `<name>`, with the module in bin/64bit and data files in
# data. That is the layout of AddExtraModulePaths in OBS 30 and 31
# (UI/window-basic-main.cpp), which OBS 33 still loads as a legacy plugin
# (frontend/plugin-manager/PluginModuleLoader_Linux.cpp and _Windows.cpp).
obs_plugin = rule(
    impl = _obs_plugin_impl,
    attrs = {
        # CFBundleIdentifier on macOS.
        "bundle_identifier": attrs.string(),
        # The shared library that OBS loads as the module.
        "library": attrs.dep(),
        "plugin_name": attrs.string(),
        # Paths below the data directory to files.
        "resources": attrs.dict(attrs.string(), attrs.source(), default = {}),
        "version": attrs.string(),
        "_target_os_type": attrs.default_only(attrs.dep(default = "prelude//os_lookup/targets:os_lookup")),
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
