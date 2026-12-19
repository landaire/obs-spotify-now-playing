load("//build_defs:obs.bzl", "python_script")

alias(
    name = "plugin",
    actual = "//crates/obs-spotify-now-playing:plugin",
    visibility = ["PUBLIC"],
)

alias(
    name = "spotify-sign-in",
    actual = "//crates/spotify-api:spotify-sign-in",
    visibility = ["PUBLIC"],
)

alias(
    name = "now-playing-preview",
    actual = "//crates/now-playing-card:now-playing-preview",
    visibility = ["PUBLIC"],
)

# `buck2 run //:install-plugin` copies obs-spotify-now-playing.plugin into
# the OBS Studio plugins directory of the current user.
python_script(
    name = "install-plugin",
    args = ["$(location //crates/obs-spotify-now-playing:plugin)"],
    script = "//build_defs:install_plugin.py",
)
