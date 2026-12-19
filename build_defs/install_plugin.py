"""Copies a plugin package into the OBS Studio plugins directory.

Usage: install_plugin.py PACKAGE

PACKAGE is the output of //:plugin: `<name>.plugin` on macOS, the `<name>`
folder elsewhere. An existing copy is replaced.
"""

import os
import shutil
import sys
from pathlib import Path


def plugins_dir():
    """The per-user plugin directory of OBS Studio, or on Windows the one
    for all users, which is the only one OBS reads there."""
    if sys.platform == "darwin":
        return Path.home() / "Library" / "Application Support" / "obs-studio" / "plugins"
    if sys.platform == "win32":
        return Path(os.environ["ProgramData"]) / "obs-studio" / "plugins"
    if sys.platform.startswith("linux"):
        config = os.environ.get("XDG_CONFIG_HOME") or str(Path.home() / ".config")
        return Path(config) / "obs-studio" / "plugins"
    raise SystemExit(f"error: installing plugins is not supported on {sys.platform}")


def main():
    if len(sys.argv) != 2:
        raise SystemExit(__doc__.strip())
    package = Path(sys.argv[1]).resolve()
    destination = plugins_dir() / package.name
    destination.parent.mkdir(parents=True, exist_ok=True)
    if destination.is_symlink() or destination.is_file():
        destination.unlink()
    elif destination.exists():
        shutil.rmtree(destination)
    # Buck2 outputs are read-only; the installed copy must be replaceable.
    shutil.copytree(package, destination, symlinks=True, copy_function=shutil.copy)
    for path in [destination, *destination.rglob("*")]:
        if not path.is_symlink():
            path.chmod(path.stat().st_mode | 0o200)
    print(f"Installed {destination}. Restart OBS to load it.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
