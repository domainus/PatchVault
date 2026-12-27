"""Opt-in network test. Downloads the real patch into an isolated Steam library."""

import asyncio
import hashlib
import json
import logging
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
DECKY = ROOT / "plugins/decky"
APPID = 741140


async def check(root: Path):
    steam = root / "steam"
    apps = steam / "steamapps"
    game = apps / "common/Baldr Sky"
    game.mkdir(parents=True)
    (apps / f"appmanifest_{APPID}.acf").write_text(
        '"AppState" { "appid" "741140" "name" "Baldr Sky" '
        '"installdir" "Baldr Sky" "buildid" "4528142" }'
    )
    data = root / "data"
    data.mkdir()
    (data / "config.json").write_text(json.dumps({"steam_root_override": str(steam)}))

    # Supply only the Decky host environment. All RPCs use the packaged executable.
    sys.path.insert(0, str(DECKY))
    sys.modules["decky"] = SimpleNamespace(
        logger=logging.getLogger("live-test"),
        DECKY_PLUGIN_DIR=str(DECKY),
        DECKY_PLUGIN_SETTINGS_DIR=str(data),
    )
    from main import Plugin
    plugin = Plugin()
    initial, = (await plugin.scan_library())["games"]
    if Path(initial["install_path"]).resolve() != game.resolve():
        raise RuntimeError("Refusing to run outside the test library")
    assert not initial["available_patches"] and not initial["installed_patches"]
    report = await plugin.discover_patches(APPID)
    patch, = report["patches"]
    assert patch["source_kind"] == "archive_org"
    assert patch["category"] == "adult_18"
    assert (await plugin.discover_patches(APPID))["checked_at"] == report["checked_at"]

    # An existing manual file must block installation without partial writes.
    old = game / "Update5.pac"
    old.write_bytes(b"existing manual patch")
    try:
        await plugin.install_patch(APPID, patch["id"])
    except RuntimeError as error:
        assert "already exists" in str(error), error
    else:
        raise AssertionError("Overwrote an existing file")
    assert old.read_bytes() == b"existing manual patch"
    assert list(game.iterdir()) == [old]
    old.unlink()

    receipt = await plugin.install_patch(APPID, patch["id"])
    assert receipt["payload_sha256"] == patch["sha256"]
    files = {f["relative_path"]: f["installed_sha256"] for f in receipt["files"]}
    assert set(files) == {"Strings.dat", "Update4.pac", "Update5.pac"}
    for name, expected in files.items():
        assert hashlib.sha256((game / name).read_bytes()).hexdigest() == expected
    installed, = (await plugin.scan_library())["games"][0]["installed_patches"]
    assert installed["state"] == "healthy"
    update, = await plugin.check_updates(APPID, False)
    assert not update["update_available"] and update["reason"] == "Mirror checksum unchanged"
    await plugin.uninstall_patch(APPID, patch["id"])
    assert not any(f.is_file() for f in game.rglob("*"))
    print("PASS: discovery, cache, collision check, verified install, update check, rollback")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as temp:
        asyncio.run(check(Path(temp)))
