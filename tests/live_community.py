"""Opt-in Linux setup test with a synthetic loose script table and the real public release."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

root = Path(__file__).resolve().parents[1]
core = root / "target/release/patchvault-core"
with tempfile.TemporaryDirectory(dir=root / "target") as tmp:
    home = Path(tmp)
    steam = home / ".local/share/Steam"
    registry = steam.parent / "unifideck"
    game = home / "Tenka Ran EN"
    for folder in [steam / "steamapps", registry, game]:
        folder.mkdir(parents=True)
    (game / "Game.exe").touch()
    (registry / "games.map").write_text(f"dlsite:1={game}/Game.exe\t{game}\t-10\n")
    (registry / "shortcuts_registry.json").write_text(json.dumps({
        "dlsite:1": {"title": "Tenka Ran RPG", "appid": -10, "appid_unsigned": 4294967286}
    }))
    (home / "config.json").write_text(json.dumps({
        "steam_root_override": str(steam), "vndb_lookup_enabled": False
    }))

    def rpc(method, **params):
        reply = json.loads(subprocess.check_output(
            [core, "--data-dir", home, "rpc"], env=dict(os.environ, HOME=tmp),
            input=json.dumps(dict(method=method, params=params)), text=True
        ))
        assert reply["ok"], reply
        return reply["result"]

    appid = rpc("scan_library")["games"][0]["appid"]
    report = rpc("discover_patches", appid=appid)
    release = next(p for p in report["patches"] if p["id"] == "gh-domainus-tenka-ran-enhancement-patch")
    assert release["install_rules"]["python_installer"] == "apply_patch.py"
    assert len(release["sha256"]) == 64
    assert rpc("discover_patches", appid=appid)["patches"] == report["patches"]
    print(release["patch_name"], "found without a subscription", flush=True)

    # Ruby Marshal 4.8 array containing one minimal Main entry, no game assets.
    scripts = game / "Data/Scripts.rvdata2"
    scripts.parent.mkdir()
    original = bytes.fromhex("04 08 5b 06 5b 08 22 06 31 22 09 4d 61 69 6e 22 06 78")
    scripts.write_bytes(original)
    save = game / "Save01.rvdata2"
    save.write_bytes(b"untouched")
    config = game / "Game.ini"
    config.write_bytes(b"unchanged")
    args = dict(appid=appid, patch_id=release["id"])
    receipt = rpc("install_patch", **args)
    assert receipt["payload_sha256"] == release["sha256"]
    assert {f["relative_path"] for f in receipt["files"]} == {"Data/Scripts.rvdata2", "tr_scaler.dll"}
    assert scripts.read_bytes() != original and (game/"tr_scaler.dll").read_bytes()[:2] == b"MZ"
    assert not (game / "apply_patch.py").exists()
    assert not (game / ".tr_patch_backup").exists()
    assert rpc("scan_library")["games"][0]["installed_patches"][0]["state"] == "healthy"
    rpc("uninstall_patch", **args)
    assert scripts.read_bytes() == original and not (game/"tr_scaler.dll").exists()
    assert save.read_bytes() == b"untouched" and config.read_bytes() == b"unchanged"
    print("Verified Python setup, two receipt files, byte-exact rollback, save and INI preserved")
