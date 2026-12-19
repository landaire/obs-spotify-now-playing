# Developing obs-spotify-now-playing

- [Buck2](https://buck2.build) builds and tests everything. `bin/buck2` runs the pinned release.
- Buck2 downloads the Rust release from `rust-toolchain.toml`, a CPython for its tools, the crates.io crates and the OBS Studio headers. It checks each against a SHA-256.
- Cargo works too, for rust-analyzer and quick checks. The libobs runtime tests only run under Buck2.
- macOS on Apple silicon is the supported host.

## How it fits together

```mermaid
flowchart LR
    A["Spotify Web API"] --> B["spotify-api Client"]
    B --> C["polling thread"]
    C --> D["Playback + decoded Artwork"]
    D --> E["Overlay (now-playing-card)"]
    E --> F["RGBA frame"]
    F --> G["OBS texture"]
```

- `crates/spotify-api` signs in with the authorization code flow with PKCE, which needs the client ID but no secret. `SignIn` listens on `127.0.0.1:8888` for the browser's callback. `SessionFile` keeps the session as JSON in OBS's plugin config folder, readable only by you, and the client stores every refreshed session there because Spotify rotates refresh tokens. It reads `GET /v1/me/player/currently-playing`. `poll::next_delay` picks the time to the next request: shorter while paused, so a resumed song shows quickly, and timed to the end of the playing track.
- `crates/now-playing-card` draws the overlay on the CPU with [tiny-skia](https://github.com/linebender/tiny-skia) and [cosmic-text](https://github.com/pop-os/cosmic-text). `Artwork::decode` derives the palette from the album art. `Overlay` holds the animation state: fades on play, pause and stop, the crossfade between tracks, and scrolling titles. It takes the time from the caller, so tests drive it with synthetic instants. `render` returns nothing when the pixels would not change, so a steady overlay is redrawn only when the progress bar moves a pixel.
- `crates/obs-spotify-now-playing` is the plugin. One polling thread serves every source in the process, and the Sign in button runs `SignIn` on another. Each source keeps an `Overlay`, uploads a new frame into a dynamic texture only when `render` returns one, and draws it with premultiplied alpha at the layout's size. The `sharpness` setting multiplies the texture size, not the source size.
- `crates/obs-sys` holds the bindgen output for libobs. `crates/obs-sys-generate` produces it.

## Licensing

OBS Studio is GPL-2.0-or-later. `crates/obs-sys` contains bindings generated from its headers and carries that license. The other crates are MIT OR Apache-2.0. A distributed plugin binary links libobs, so it is distributed under the GPL. The Inter font in `crates/now-playing-card/fonts` is under the SIL Open Font License.

## Setup

Run `./bootstrap.sh` once, or just run `bin/buck2`, which bootstraps itself. It installs [DotSlash](https://dotslash-cli.com) into `.tools` and reports any host tools that are missing.

Add `bin` to your `PATH` to type `buck2`. The [Nix](https://nixos.org) flake (`nix develop`) and [devenv](https://devenv.sh) shells do this and also provide Cargo, [reindeer](https://github.com/facebookincubator/reindeer), cargo-insta and Python.

### macOS and the Xcode license

Buck2 links with the clang on your `PATH`. If Xcode is installed but its license is not accepted, `/usr/bin/clang` and `xcrun` fail. Either accept it with `sudo xcodebuild -license`, or use the Command Line Tools:

```sh
export DEVELOPER_DIR=/Library/Developer/CommandLineTools
```

Buck2 does not pass `DEVELOPER_DIR` to rustc, so also add this to `.buckconfig.local`:

```ini
[macos]
  developer_dir = /Library/Developer/CommandLineTools
```

The Buck2 daemon keeps the environment it started with. Run `buck2 kill` after changing `DEVELOPER_DIR`.

## Build

```sh
buck2 build //...
buck2 build -m release //...
```

Without `-m release` the build is debug, like Cargo's dev profile. Useful targets:

- `//:plugin` is `obs-spotify-now-playing.plugin`.
- `//:spotify-sign-in` signs in from the command line and writes the same session file as the plugin. It takes the client ID from `--client-id` or a piped `CLIENT_ID=` line. `--check` prints what is playing with the stored session.
- `//:now-playing-preview` draws every layout and state into PNG files, without OBS or Spotify:

```sh
buck2 run //:now-playing-preview -- /tmp/now-playing-preview
```

## Test

```sh
buck2 test //...
buck2 test //... --exclude requires_obs
```

Tests labeled `requires_obs` link and load libobs from OBS Studio. They expect it at `/Applications/OBS.app`. Set another path in `.buckconfig.local`:

```ini
[obs]
  app_path = /path/to/OBS.app
```

`crates/obs-spotify-now-playing/tests/runtime.rs` starts a headless libobs with the OpenGL renderer, registers the source with a fixture feed instead of Spotify, and reads back what it draws.

Snapshot tests use [insta](https://insta.rs). Review changed snapshots with `cargo insta review`.

## Install the plugin

```sh
buck2 run -m release //:install-plugin
```

This copies `obs-spotify-now-playing.plugin` into `~/Library/Application Support/obs-studio/plugins`, replacing an existing copy. Restart OBS Studio to load it. The plugin logs to the OBS log with the prefix `[obs-spotify-now-playing]`.

## After changing a Cargo.toml

Buck2 does not read Cargo manifests. After adding or changing a dependency:

1. Update the crate's `BUCK` file to match.
2. Run `reindeer buckify` to regenerate `third-party/rust/BUCK` from `Cargo.lock`.

A dev-dependency must also be listed in `third-party/rust/Cargo.toml`, because reindeer only generates rules for normal dependencies. A crate with a build script needs a `third-party/rust/fixups/<crate>/fixups.toml`.

## Regenerate the libobs bindings

```sh
buck2 run //crates/obs-sys-generate:update
```

This runs `obs-sys-generate` over the headers of the pinned OBS Studio release (`third-party/obs/BUCK`) and rewrites `crates/obs-sys/src/bindings/<target>.rs` for the host. It needs libclang, which comes with Xcode or the Command Line Tools on macOS.

`//crates/obs-sys-generate:test-bindings-current` generates the bindings into `buck-out` and fails when they differ from the checked-in file.

## Update the Rust release

1. Change `channel` in `rust-toolchain.toml`.
2. Run `python3 toolchains/update_rust_release.py` to pin the new archives in `toolchains/rust_release.bzl`.

`python3 toolchains/update_rust_release.py --check` fails if the two disagree.

## Remote cache

Buck2 uses a remote action cache when a `[buck2_re_client]` section names an `engine_address`, for example in `.buckconfig.local`. Actions still run locally.
