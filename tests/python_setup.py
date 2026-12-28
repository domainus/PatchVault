"""Exercise disposable Python setup with an isolated game on Linux."""
import hashlib
import json
import subprocess
import tempfile
import zipfile
from pathlib import Path

root = Path(__file__).resolve().parents[1]
core = root / "target/release/patchvault-core"

with tempfile.TemporaryDirectory(dir=root / "target") as tmp:
    base = Path(tmp)
    game = base / "steamapps/common/Example"
    game.mkdir(parents=True)
    (base / "steamapps/appmanifest_123.acf").write_text(
        '"AppState" { "appid" "123" "name" "Example" "installdir" "Example" }'
    )
    (base / "config.json").write_text(json.dumps({"steam_root_override": tmp}))
    original = game / "original.txt"
    original.write_text("base")
    (game / "Save01.rvdata2").write_text("private")
    outside = base / "outside"
    outside.write_text("private")

    def rpc(method, fail=False, **params):
        reply = json.loads(subprocess.run(capture_output=True, args=
            [core, "--data-dir", tmp, "rpc"], text=True,
            input=json.dumps(dict(method=method, params=dict(appid=123, **params)))).stdout)
        assert reply["ok"] != fail, reply
        return reply

    def install(code, fail=False, bad_hash=False):
        path = base / "package.zip"
        with zipfile.ZipFile(path, "w") as package:
            package.writestr("release/setup_game.py", "from pathlib import Path\nimport sys\ng = Path(sys.argv[1])\n" + code)
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        patch = dict(id="example", steam_appid=123, game_title="Example", patch_name="Example patch",
                     publisher="Example", version="1", source_kind="local_archive",
                     source_label="Test", sha256="0"*64 if bad_hash else digest,
                     download=dict(kind="local_path", path=str(path)),
                     install_rules=dict(python_installer="setup_game.py"))
        return rpc("install_patch", fail=fail, patch=patch)

    for code in [
        '(g/"original.txt").write_text("bad"); sys.exit(2)',
        '(g/"original.txt").unlink()',
        '(g/"link").symlink_to("/usr/bin/python3")',
        '(g/"Save01.rvdata2").write_text("bad")',
        '(g/"new.txt").write_text("bad"); sys.exit(int("--verify" in sys.argv))',
        'pass',
    ]:
        install(code, fail=True)
        assert original.read_text() == "base" and not (game / "new.txt").exists()
        assert (game / "Save01.rvdata2").read_text() == "private"

    code = f"""
assert not Path({str(outside)!r}).exists()
assert not (g / 'Save01.rvdata2').exists()
assert not (g / '.patchvault').exists()
assert (g / 'original.txt').read_text() == 'base'
(g / 'original.txt').write_text('patched')
(g / 'new.txt').write_text('new')
"""
    install(code, fail=True, bad_hash=True)
    install(code)
    install(code.replace("'patched'", "'updated'"))
    assert original.read_text() == "updated" and (game / "new.txt").exists()
    install('sys.exit(1)', fail=True)
    assert original.read_text() == "updated"
    # A later release from the same repository can switch to a plain ZIP.
    overlay = base / "overlay.zip"
    with zipfile.ZipFile(overlay, "w") as package:
        package.writestr("original.txt", "zip update")
        package.writestr("scaler.dll", "fixture")
    patch = dict(id="example", steam_appid=123, game_title="Example", patch_name="Example patch",
                 publisher="Example", version="2", source_kind="github_repo", tags=["github-zip"],
                 source_label="Test", sha256=hashlib.sha256(overlay.read_bytes()).hexdigest(),
                 download=dict(kind="local_path", path=str(overlay)), install_rules={})
    receipt = rpc("install_patch", patch=patch)["result"]
    assert not receipt["install_rules"].get("python_installer")
    assert original.read_text() == "zip update" and not (game / "new.txt").exists()
    assert (game / "scaler.dll").is_file()
    rpc("uninstall_patch", patch_id="example")
    assert not (game / "scaler.dll").exists()
    assert original.read_text() == "base" and not (game / "new.txt").exists()
    assert outside.read_text() == "private"
    print("Python isolation, hash checks, failed verification, update and rollback passed")

    path = base / "local.zip"
    with zipfile.ZipFile(path, "w") as package:
        package.writestr("release/install.py", "from pathlib import Path\nimport sys\n"
                         "(Path(sys.argv[1]) / 'local.txt').write_text('installed')")
    receipt = rpc("install_local", path=str(path))["result"]
    assert (game / "local.txt").read_text() == "installed"
    assert not (game / "install.py").exists()
    rpc("uninstall_patch", patch_id=receipt["patch_id"])
    with zipfile.ZipFile(path, "a") as package:
        package.writestr("release/apply_patch.py", "pass")
    reply = rpc("install_local", path=str(path), fail=True)
    assert "Multiple Python installers" in str(reply) and not (game / "local.txt").exists()
    print("Local ZIP auto-detection, rollback and ambiguous installer rejection passed")
