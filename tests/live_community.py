"""Opt-in test of public ZIP releases on disposable UniFiDeck game folders."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile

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

    def rpc(method, **params):
        proc = subprocess.run(
            [core, "--data-dir", home, "rpc"], env=dict(os.environ, HOME=tmp),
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
        rpc("uninstall_patch", **args)
        assert original == snapshot(game)
        print(title, patch["version"], len(receipt["files"]), "files verified and restored", flush=True)
