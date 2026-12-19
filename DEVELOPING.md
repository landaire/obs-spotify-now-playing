# Developing obs-spotify-now-playing

- [Buck2](https://buck2.build) builds and tests everything. `bin/buck2` runs the pinned release.
- Buck2 downloads the Rust release from `rust-toolchain.toml`, a CPython for its tools, the crates.io crates and the OBS Studio headers. It checks each against a SHA-256.
- Cargo works too, for rust-analyzer and quick checks. The libobs runtime tests only run under Buck2.
- Buck2 builds for the host it runs on. macOS on Apple silicon and Intel, Linux on x86_64 and arm64, and Windows on x86_64 are supported. [CI](#ci) builds and tests on each of them.

## How it fits together

```mermaid
flowchart LR
    A["Spotify Web API"] --> B["spotify-api Client"]
    B --> C["polling thread"]
    C --> D["Playback + decoded Artwork"]
    D --> E["Overlay (now-playing-card)"]
    E --> F["RGBA frame"]
    F --> G["OBS texture"]
    H["OBS audio source"] --> I["capture callback"]
    I --> J["SampleQueue"]
    J --> K["Analyzer (audio-analysis)"]
    K --> E
```

- `crates/spotify-api` signs in with the authorization code flow with PKCE, which needs the client ID but no secret. `SignIn` listens on `127.0.0.1:8888` for the browser's callback. `SessionFile` keeps the session as JSON in OBS's plugin config folder, readable only by you, and the client stores every refreshed session there because Spotify rotates refresh tokens. It reads `GET /v1/me/player/currently-playing`. `poll::next_delay` picks the time to the next request: shorter while paused, so a resumed song shows quickly, and timed to the end of the playing track.
- `crates/now-playing-card` draws the overlay on the CPU with [tiny-skia](https://github.com/linebender/tiny-skia) and [cosmic-text](https://github.com/pop-os/cosmic-text). `Artwork::decode` derives the palette from the album art. `Overlay` holds the animation state: fades on play, pause and stop, the crossfade between tracks, and scrolling titles. It takes the time from the caller, so tests drive it with synthetic instants. `render` returns nothing when the pixels would not change, so a steady overlay is redrawn only when the progress bar moves a pixel.
- `crates/obs-spotify-now-playing` is the plugin. One polling thread serves every source in the process, and the Sign in button runs `SignIn` on another. Each source keeps an `Overlay`, uploads a new frame into a dynamic texture only when `render` returns one, and draws it with premultiplied alpha at the layout's size. The `sharpness` setting multiplies the texture size, not the source size.
- `crates/audio-analysis` turns audio into what the visualizer draws: a waveform held still on zero crossings, frequency levels from an FFT, and a loudness history in fixed 25 ms steps. Levels and loudness follow an adaptive reference, so quiet OBS inputs fill the visualizer like loud ones, and audio below -70 dBFS counts as silence. Smoothing uses the caller's clock, so the look does not depend on the frame rate.
- The plugin's `audio.rs` registers an OBS audio capture callback on the chosen source. The callback mixes the planar float audio to mono into a bounded `SampleQueue`, and the source drains it into its `Analyzer` once a frame. The tap holds only a weak reference, so deleting the audio source in OBS works, and it attaches again when a source with that name appears.
- `crates/obs-sys` holds the bindgen output for libobs. `crates/obs-sys-generate` produces it.

## Licensing

OBS Studio is GPL-2.0-or-later. `crates/obs-sys` contains bindings generated from its headers and carries that license. The other crates are MIT OR Apache-2.0. A distributed plugin binary links libobs, so it is distributed under the GPL. The Inter font in `crates/now-playing-card/fonts` is under the SIL Open Font License.

## Setup

Run `./bootstrap.sh` once, or just run `bin/buck2`, which bootstraps itself. It installs [DotSlash](https://dotslash-cli.com) into `.tools` and reports any host tools that are missing.

On Windows, run `bin\buck2.cmd`, which runs `bootstrap.ps1`.

Add `bin` to your `PATH` to type `buck2`. The [Nix](https://nixos.org) flake (`nix develop`) and [devenv](https://devenv.sh) shells do this and also provide Cargo, [reindeer](https://github.com/facebookincubator/reindeer), cargo-insta and Python.

### Linux packages

Buck2 compiles and links with GCC (`gcc` and `g++`). The bindings generator needs libclang. `ureq` uses OpenSSL through `native-tls`, and the `openssl-sys` build script finds it with pkg-config. On Debian and Ubuntu:

```sh
sudo apt-get install g++ libclang-dev libssl-dev pkg-config
```

### Windows tools

Install the [Visual Studio Build Tools](https://visualstudio.microsoft.com/downloads/) with the C++ workload. The bindings generator also needs [LLVM](https://github.com/llvm/llvm-project/releases), which provides libclang. Windows limits paths to 260 characters unless long paths are enabled, and `bootstrap.ps1` reports when they are not.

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

- `//:plugin` is the plugin as OBS loads it: the bundle `obs-spotify-now-playing.plugin` on macOS, and on Linux and Windows the folder `obs-spotify-now-playing` with the module in `bin/64bit`.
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

Tests labeled `requires_obs` link and load libobs from OBS Studio. They build only on macOS and expect it at `/Applications/OBS.app`. Set another path in `.buckconfig.local`:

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

This copies the plugin into the OBS plugins folder, replacing an existing copy. The folder is `~/Library/Application Support/obs-studio/plugins` on macOS, `~/.config/obs-studio/plugins` on Linux, and `C:\ProgramData\obs-studio\plugins` on Windows. Restart OBS Studio to load it. The plugin logs to the OBS log with the prefix `[obs-spotify-now-playing]`.

## After changing a Cargo.toml

Buck2 does not read Cargo manifests. After adding or changing a dependency:

1. Update the crate's `BUCK` file to match.
2. Run `reindeer buckify` to regenerate `third-party/rust/BUCK` from `Cargo.lock`.

A dev-dependency must also be listed in `third-party/rust/Cargo.toml`, because reindeer only generates rules for normal dependencies. A crate with a build script needs a `third-party/rust/fixups/<crate>/fixups.toml`.

## Regenerate the libobs bindings

```sh
buck2 run //crates/obs-sys-generate:update
```

This runs `obs-sys-generate` over the headers of the pinned OBS Studio release (`third-party/obs/BUCK`) and rewrites `crates/obs-sys/src/bindings/<target>.rs` for the host. It needs libclang, which comes with Xcode or the Command Line Tools on macOS. The bindings for Windows link libobs as `raw-dylib`, because OBS ships `obs.dll` without an import library.

Each target's bindings are generated on that target, with its system headers. The `Bindings` workflow does this on every platform when the generator or the OBS release changes, and can be started by hand. Download its output and copy it over the checked-in files:

```sh
gh workflow run bindings.yml --ref <branch>
gh run download <run id> --dir /tmp/bindings
cp /tmp/bindings/bindings-*/*.rs crates/obs-sys/src/bindings/
```

`//crates/obs-sys-generate:test-bindings-current` generates the bindings into `buck-out` and fails when they differ from the checked-in file. `buck2 test //...` runs it on each platform.

## CI

`.github/workflows/ci.yml` runs on every push and pull request, on macOS (arm64 and x86_64), Linux (x86_64 and arm64) and Windows (x86_64). It runs `buck2 build //...` and `buck2 test //... --exclude requires_obs`, builds `//:plugin` in release mode, and uploads it as `obs-spotify-now-playing-<platform>.zip`. The macOS jobs install OBS Studio with Homebrew and also run the `requires_obs` tests. The Linux packages are built on Ubuntu 24.04, so they need its glibc or a newer one.

## Release

Push a tag that starts with `v`:

```sh
jj tag set v0.1.0 -r main
jj git push --tag v0.1.0
```

CI then creates a GitHub release for the tag with the five plugin zips. Update `version` in `Cargo.toml` and `WORKSPACE_VERSION` in `build_defs/workspace.bzl` before you tag.

## Update the Rust release

1. Change `channel` in `rust-toolchain.toml`.
2. Run `python3 toolchains/update_rust_release.py` to pin the new archives in `toolchains/rust_release.bzl`.

`python3 toolchains/update_rust_release.py --check` fails if the two disagree.

## Remote cache

Buck2 uses a remote action cache when a `[buck2_re_client]` section names an `engine_address`, for example in `.buckconfig.local`. Actions still run locally.
