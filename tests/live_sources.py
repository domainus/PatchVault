"""Opt-in discovery checks with no feeds, account, or VNDB. No game downloads."""
import json
from pathlib import Path
import subprocess
import tempfile

root = Path(__file__).resolve().parents[1]
core = root / "target/release/patchvault-core"
cases = {
    3196500: ("Wayblazer Dämmerung", "shiravune"),
    1933660: ("Demons Roots", "Kagura Games"),
    333600: ("NEKOPARA Vol. 1", "Denpasoft"),
    2430690: ("Clover Day's Plus", "nekonyan"),
}
with tempfile.TemporaryDirectory(dir=root / "target") as tmp:
    base = Path(tmp)
    apps = base / "steamapps"
    (base / "config.json").write_text(json.dumps({
        "steam_root_override": tmp, "vndb_lookup_enabled": False
    }))
    for appid, (title, expected) in cases.items():
        (apps / "common" / str(appid)).mkdir(parents=True)
        (apps / f"appmanifest_{appid}.acf").write_text(
            f'"AppState" {{ "appid" "{appid}" "name" "{title}" "installdir" "{appid}" }}'
        )
        msg = json.dumps(dict(method="discover_patches", params=dict(appid=appid)))
        result = json.loads(subprocess.check_output(
            [core, "--data-dir", tmp, "rpc"], input=msg, text=True
        ))
        assert result["ok"], result
        report = result["result"]
        assert report["vndb"] is None
        direct = [p["source_kind"] for p in report["patches"]]
        portals = [p["publisher"] for p in report["portals"]]
        print(title, direct, portals, report["warnings"], flush=True)
        if expected == "nekonyan":
            assert direct.count(expected) == 2
        elif expected == "shiravune":
            assert expected in direct
        else:
            assert expected in portals
