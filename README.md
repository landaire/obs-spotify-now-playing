# obs-spotify-now-playing

An [OBS Studio](https://obsproject.com) source that shows what you are playing on [Spotify](https://open.spotify.com).

- Shows the album art, song, artist, album and a progress bar.
- Takes its colors from the album art, so each song gets its own look.
- Fades out when you pause and back in when you play.
- Comes in three layouts: a card, a tall tile, and a thin strip.
- Scales like any other source, and stays sharp when you make it bigger.

![The Card, Strip and Tile layouts captured from OBS](docs/images/obs.png)

![The layouts with other album art](docs/images/layouts.png)

It runs on macOS (Apple silicon and Intel), Linux (x86_64 and ARM) and Windows (x86_64).

## Install

Download the zip for your computer from the [Releases page](https://github.com/landaire/obs-spotify-now-playing/releases). Unzip it into the OBS plugins folder, and create the folder if it does not exist.

| Computer | Zip | Plugins folder |
| --- | --- | --- |
| Mac with Apple silicon | `obs-spotify-now-playing-macos-arm64.zip` | `~/Library/Application Support/obs-studio/plugins` |
| Mac with Intel | `obs-spotify-now-playing-macos-x86_64.zip` | `~/Library/Application Support/obs-studio/plugins` |
| Linux on x86_64 | `obs-spotify-now-playing-linux-x86_64.zip` | `~/.config/obs-studio/plugins` |
| Linux on ARM | `obs-spotify-now-playing-linux-arm64.zip` | `~/.config/obs-studio/plugins` |
| Windows | `obs-spotify-now-playing-windows-x86_64.zip` | `C:\ProgramData\obs-studio\plugins` |

The plugin is not notarized by Apple, so macOS blocks it after you download it. Clear the download flag after unzipping:

```sh
xattr -dr com.apple.quarantine ~/Library/Application\ Support/obs-studio/plugins/obs-spotify-now-playing.plugin
```

Restart OBS.

### Build from source

Build the plugin and install it into the same folder (see [DEVELOPING.md](DEVELOPING.md) for setup):

```sh
bin/buck2 run -m release //:install-plugin
```

Restart OBS.

## Add the overlay

In a scene, add a source and choose **Spotify Now Playing**. Move and scale it like an image.

## Sign in to Spotify

The plugin reads your playback through the [Spotify Web API](https://developer.spotify.com/documentation/web-api), so it needs a Spotify app and your permission once.

1. Create an app in the [Spotify developer dashboard](https://developer.spotify.com/dashboard), or use one you have.
2. Add `http://127.0.0.1:8888/callback` to the app's redirect URIs.
3. Open the source's properties, paste the app's client ID into **Spotify client ID**, and click **Sign in**.

Your browser opens Spotify's consent page. After you agree, the overlay connects. The plugin keeps your session in OBS's settings folder, so you sign in once for every source and scene. The app's client secret is not needed. **Sign out** forgets the session.

The top of the properties shows whether the plugin is connected.

## Settings

| Setting | What it does |
| --- | --- |
| Layout | Card, Tile or Strip. |
| Show album, Show progress | Hide the album line (Card only) or the progress bar. |
| Fade out while paused | Fades the overlay out when you pause. When off, a paused song stays on screen, dimmed. |
| Audio source | The OBS audio the visualizer follows, such as Desktop Audio or an application capture of Spotify. With a source set, the bars next to NOW PLAYING move with the music. |
| Visualizer | Draws the music behind the text, and fills the Strip. Pick a waveform style such as Oscilloscope, or a levels style such as Spectrum bars. |
| Visualizer colors | A gradient from the album art, your accent color, or white. |
| Accent color | Take the accent from the album art, or pick a fixed color. |
| Background opacity | How much of the scene shows through the background. |
| Font | Inter is built in. You can pick any font installed on your computer. Songs in scripts the font lacks, such as Japanese, fall back to a system font. |
| Sharpness | Draws the overlay at 1x, 2x or 3x its size. Raise it if the text looks soft after you scale the source up. |

The overlay hides itself when nothing is playing.

![Playing, paused, fading, changing songs, a long title and a Japanese title](docs/images/states.png)

![The six visualizer styles in the Strip, and two levels styles in the Card, captured from OBS](docs/images/visualizer.png)

## License

The plugin's own code is available under either the [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE) license. `crates/obs-sys` is generated from OBS Studio's headers and is [GPL-2.0-or-later](crates/obs-sys/LICENSE). The plugin binary links OBS, so it is distributed under the GPL. The bundled [Inter](https://rsms.me/inter/) font is under the [SIL Open Font License](crates/now-playing-card/fonts/OFL.txt).
