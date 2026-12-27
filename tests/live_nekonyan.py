"""Opt-in publisher test. Only the isolated library receives the download."""
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

root = Path(__file__).resolve().parents[1]
core = root / "target/release/patchvault-core"
with tempfile.TemporaryDirectory(dir=root / "target") as tmp:
    base = Path(tmp)
    game = base / "steamapps/common/Aokana"
    data = game / "Aokana_Data"
    data.mkdir(parents=True)
    (base / "config.json").write_text(json.dumps({"steam_root_override": tmp, "vndb_lookup_enabled": False}))
    (base / "steamapps/appmanifest_1044620.acf").write_text(
        '"AppState" { "appid" "1044620" "name" "Aokana - Four Rhythms Across the Blue" "installdir" "Aokana" }'
    )

    def rpc(method, **params):
        msg = json.dumps(dict(method=method, params=dict(appid=1044620, **params)))
        r = json.loads(subprocess.check_output([core, "--data-dir", tmp, "rpc"], text=True, input=msg))
        assert r["ok"], r
        return r["result"]

    report = rpc("discover_patches")
    print(report["warnings"], flush=True)
    patch, = [p for p in report["patches"] if p["source_kind"] == "nekonyan"]
    assert "Perfect Edition" in patch["patch_name"] and not report["detected"]
    print(patch["patch_name"], flush=True)
    receipt = rpc("install_patch", patch_id=patch["id"])
    assert [f["relative_path"] for f in receipt["files"]] == ["Aokana_Data/adult.dat"]
    target = data / "adult.dat"
    with target.open("rb") as f:
        digest = hashlib.file_digest(f, "sha256").hexdigest()
        print(digest, flush=True)
    check, = rpc("check_updates", refresh=False)
    assert not check["update_available"] and check["reason"] == "Up to date", check
    original = base / "saved.dat"
    shutil.copyfile(target, original)
    rpc("uninstall_patch", patch_id=patch["id"])
    assert not target.exists()
    data.mkdir(exist_ok=True)
    original.rename(target)
    assert rpc("discover_patches")["detected"]
    with target.open("rb") as f:
        assert hashlib.file_digest(f, "sha256").hexdigest() == digest
    print("PASS: publisher discovery, install, update check and manual detection")
