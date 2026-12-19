"""Copies a plugin bundle into the current user's OBS Studio plugins directory.

Usage: install_plugin.py BUNDLE

An existing copy of the bundle is replaced.
"""

import shutil
import sys
from pathlib import Path

PLUGINS_DIR = Path.home() / "Library" / "Application Support" / "obs-studio" / "plugins"


def main():
    if len(sys.argv) != 2:
        raise SystemExit(__doc__.strip())
    if sys.platform != "darwin":
        raise SystemExit(f"error: installing plugins is not supported on {sys.platform}")
    bundle = Path(sys.argv[1]).resolve()
    destination = PLUGINS_DIR / bundle.name
    destination.parent.mkdir(parents=True, exist_ok=True)
    if destination.is_symlink() or destination.is_file():
        destination.unlink()
    elif destination.exists():
        shutil.rmtree(destination)
    # Buck2 outputs are read-only; the installed copy must be replaceable.
    shutil.copytree(bundle, destination, symlinks=True, copy_function=shutil.copy)
    for path in [destination, *destination.rglob("*")]:
        if not path.is_symlink():
            path.chmod(path.stat().st_mode | 0o200)
    print(f"Installed {destination}. Restart OBS to load it.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
