"""Offline integration test for the macOS Millennium core."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def check(binary: Path, home: Path) -> None:
    steam = home / "Library/Application Support/Steam"
    bundle = steam / "Steam.AppBundle/Steam/Contents/MacOS"
    registry = home / ".local/share/unifideck"
    game = home / "Sample Game"
    patch = home / "patch"
    for directory in (bundle, steam / "steamapps", registry, game, patch):
        directory.mkdir(parents=True)
    (game / "Game.exe").write_bytes(b"MZ")
    (game / "data.txt").write_text("before")
    (patch / "data.txt").write_text("after")
    (registry / "games.map").write_text(f"dlsite:1={game}/Game.exe\t{game}\t-10\n")
    appid = 4294967286
    (registry / "shortcuts_registry.json").write_text(json.dumps({
        "dlsite:1": {"title": "Sample", "appid": -10, "appid_unsigned": appid},
    }))

    def run(*args):
        process = subprocess.run(
            [binary, "--steam-root", bundle, "--data-dir", home / "data", *args],
            env=dict(os.environ, HOME=str(home)), capture_output=True, check=True,
        )
        response = json.loads(process.stdout)
        assert response["ok"], response
        return response["result"]

    assert [g["appid"] for g in run("scan-library")["games"]] == [appid]
    receipt = run("install-local", "--appid", str(appid), "--path", patch, "--name", "Sample")
    assert (game / "data.txt").read_text() == "after"
    run("uninstall", "--appid", str(appid), "--patch-id", receipt["patch_id"])
    assert (game / "data.txt").read_text() == "before"


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        check(Path(sys.argv[1]).resolve(), Path(tmp).resolve())
