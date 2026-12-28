"""Opt-in test of public ZIP releases on disposable UniFiDeck game folders."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

root = Path(__file__).resolve().parents[1]
core = root / "target/release/patchvault-core"
games = {
    "Tenka Ran RPG": ("tenka-ran-enhancement-patch", "tr_scaler.dll"),
    "King Exit": ("king-exit-enhancement-patch", "ke_scaler.dll"),
    "Red Hood’s Woods": ("red-hoods-woods-english-patch", "rhw_scaler.dll"),
    "Monster Girl Quest! Complete Trilogy": ("mgq-save-anywhere-patch", "mgq_pad.dll"),
}

with tempfile.TemporaryDirectory(dir=root / "target") as tmp:
    home = Path(tmp)
    steam = home / ".local/share/Steam"
    registry = steam.parent / "unifideck"
    (steam / "steamapps").mkdir(parents=True)
    registry.mkdir()
    shortcuts = {}
    with (registry / "games.map").open("w") as mapping:
        for n, title in enumerate(games, 10):
            game = home / title
            game.mkdir()
            (game / "Game.exe").touch()
            (game / "Game.ini").write_bytes(b"original")
            (game / "Save01.rvdata2").write_bytes(b"untouched")
            (game / "system").mkdir()
            (game / "system/config_bgmvol.jpg").write_bytes(b"original")
            key = f"selfhosted:{n}"
            mapping.write(f"{key}={game}/Game.exe\t{game}\t{-n}\n")
            shortcuts[key] = dict(title=title, appid=-n, appid_unsigned=2**32-n)
    (registry / "shortcuts_registry.json").write_text(json.dumps(shortcuts))
    (home / "config.json").write_text(json.dumps({
        "steam_root_override": str(steam), "vndb_lookup_enabled": False
    }))

    # Test the public-page path even when the machine has REST quota left.
    (home / "cache").mkdir(exist_ok=True)
    (home / "cache/github-public.retry").write_text(str(int(time.time()) + 3600))

    def rpc(method, offline=False, **params):
        env = dict(os.environ, HOME=tmp)
        if offline:
            env.update(HTTPS_PROXY="http://127.0.0.1:1", https_proxy="http://127.0.0.1:1",
                       NO_PROXY="", no_proxy="")
        proc = subprocess.run(
            [core, "--data-dir", home, "rpc"], env=env,
            input=json.dumps(dict(method=method, params=params)), text=True, capture_output=True
        )
        reply = json.loads(proc.stdout)
        assert reply["ok"], reply.get("error")
        return reply["result"]

    def snapshot(folder):
        return {p.relative_to(folder): hashlib.sha256(p.read_bytes()).hexdigest()
                for p in folder.rglob("*") if p.is_file() and ".patchvault" not in p.parts}

    library = rpc("scan_library")["games"]
    assert len(library) == len(games)
    for entry in library:
        title, appid = entry["name"], entry["appid"]
        repo, required = games[title]
        game = home / title
        original = snapshot(game)
        report = rpc("discover_patches", appid=appid)
        assert not report.get("local_conflict"), report["warnings"]
        assert not any("Checking installed files" in w for w in report["warnings"]), report["warnings"]
        matches = [p for p in report["patches"] if p["id"].startswith("gh-domainus-")]
        assert [p["id"] for p in matches] == ["gh-domainus-" + repo], (title, report["warnings"])
        patch = matches[0]
        assert "github-zip" in patch["tags"] and not patch["install_rules"].get("python_installer")
        args = dict(appid=appid, patch_id=patch["id"])
        receipt = rpc("install_patch", **args)
        assert receipt["payload_sha256"] == patch["sha256"]
        installed = snapshot(game)
        assert Path(required) in installed and not receipt["launch_options_hint"]
        assert installed[Path("Save01.rvdata2")] == original[Path("Save01.rvdata2")]
        for file in receipt["files"]:
            assert installed[Path(file["relative_path"])] == file["installed_sha256"]
        if title == "Tenka Ran RPG":
            receipt_path = game / ".patchvault/receipts" / (patch["id"] + ".json")
            receipt["version"] = "older-test-release"
            receipt_path.write_text(json.dumps(receipt))
            check = rpc("check_updates", appid=appid, refresh=False)[0]
            assert check["update_available"] and check["latest_version"] == patch["version"], check
            updated = rpc("update_patch", **args)
            assert updated["payload_sha256"] == patch["sha256"]
            failed = rpc("check_updates", appid=appid, refresh=False, offline=True)[0]
            assert failed["reason"].startswith("Could not verify") and not failed["latest_version"], failed
            print("Rate-limited update and offline status verified", flush=True)
        rpc("uninstall_patch", **args)
        assert original == snapshot(game)
        print(title, patch["version"], len(receipt["files"]), "files verified and restored", flush=True)
