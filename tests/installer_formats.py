"""Linux integration check with an isolated library, MinGW fixture and recording launcher."""

from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import time
import zipfile

ROOT = Path(__file__).resolve().parents[1]
CORE = ROOT / "target/release/patchvault-core"


def check(base):
    core = Path(shutil.copy2(CORE, base))
    steam = base / "steam"
    game = steam / "steamapps/common/Test"
    game.mkdir(parents=True)
    (steam / "steamapps/appmanifest_123.acf").write_text(
        '"AppState" { "appid" "123" "name" "Test" "installdir" "Test" "buildid" "1" }'
    )
    (base / "config.json").write_text(json.dumps({"steam_root_override": str(steam)}))
    env = dict(os.environ, PATH=f"{base}:{os.environ['PATH']}")
    env.update(HOME=str(base), XDG_CONFIG_HOME=str(base / ".config"))
    launcher = base / "protontricks-launch"
    launcher.write_text('#!/bin/sh\nprintf "%s\\n" "$@" > "$0.args"\n')
    launcher.chmod(0o700)
    args = base / "protontricks-launch.args"

    def rpc(method, fail=False, **params):
        message = json.dumps(dict(method=method, params=dict(appid=123, **params)))
        reply = json.loads(
            subprocess.run(
                [core, "--data-dir", base, "rpc"],
                input=message,
                text=True,
                env=env,
                stdout=subprocess.PIPE,
            ).stdout
        )
        assert reply["ok"] != fail, reply
        return reply.get("result")

    downloads = base / "Downloads"
    downloads.mkdir()
    since = int(time.time() * 1000) - 50
    archive = downloads / "Browser patch.zip"
    partial = downloads / "Browser patch.zip.part"
    with zipfile.ZipFile(archive, "w") as z:
        z.writestr("translation.dat", b"translation")
    partial.touch()
    time.sleep(2.1)
    assert rpc("recent_downloads", since=since) == []
    partial.unlink()
    downloaded, = rpc("recent_downloads", since=since)
    assert Path(downloaded["path"]) == archive and downloaded["size"] == archive.stat().st_size
    receipt = rpc("install_local", path=downloaded["path"])
    assert (game / "translation.dat").read_bytes() == b"translation"
    rpc("uninstall_patch", patch_id=receipt["patch_id"])
    assert archive.exists() and not (game / "translation.dat").exists()
    print("Browser download selection, partial exclusion, import and rollback passed")
    (item,) = rpc("scan_library")["games"]
    if Path(item["install_path"]).resolve() != game:
        raise RuntimeError("Unexpected library")
    data = base / "script.dat"
    data.write_bytes(b"updated")
    (game / data.name).write_bytes(b"original")
    setup = base / "setup.exe"
    subprocess.run(
        ["x86_64-w64-mingw32-gcc", "-s", "-x", "c", "-", "-o", setup],
        input=b"int main(void){return 0;}",
        check=True,
    )

    def detect(package, rules=None):
        cache = base / "cache"
        cache.mkdir(exist_ok=True)
        # Keep the test offline, using a cached empty search and a local catalog source.
        (cache / "discovery-v5-123.json").write_text(
            json.dumps(
                dict(
                    appid=123,
                    title="Test",
                    checked_at=datetime.now(timezone.utc).isoformat(),
                    patches=[],
                    review=[],
                    warnings=[],
                    vndb=None,
                )
            )
        )
        patch = dict(
            id="test-patch",
            steam_appid=123,
            game_title="Test",
            patch_name="Patch",
            source_kind="local_archive",
            download=dict(kind="local_path", path=str(package)),
            install_rules=rules or {},
        )
        (cache / "catalog.json").write_text(json.dumps(dict(patches=[patch])))
        result = rpc("discover_patches")
        assert result["detected"], result
        assert rpc("scan_library")["games"][0]["installed_patches"][0]["receipt"][
            "detected"
        ]
        (game / ".patchvault/receipts/test-patch.json").unlink()
        (cache / "catalog.json").unlink()

    for suffix, flag in [
        ("tar", "-cf"),
        ("tar.gz", "-czf"),
        ("tar.xz", "-cJf"),
        ("tar.bz2", "-cjf"),
        ("tar.zst", "--zstd"),
        ("7z", None),
        ("rar", None),
        ("cab", None),
        ("exe", None),
    ]:
        archive = base / f"patch.{suffix}"
        if flag:
            subprocess.run(
                [
                    "tar",
                    flag,
                    *(["-cf"] if flag == "--zstd" else []),
                    archive,
                    data.name,
                ],
                cwd=base,
                check=True,
            )
        elif suffix == "cab":
            payload = data.read_bytes()
            record = (
                struct.pack("<IIHHHH", len(payload), 0, 0, 0, 0, 32)
                + data.name.encode()
                + b"\0"
            )
            offset = 44 + len(record)
            header = struct.pack(
                "<4sIIIIIBBHHHHH",
                b"MSCF",
                0,
                offset + 8 + len(payload),
                0,
                44,
                0,
                3,
                1,
                1,
                1,
                0,
                0,
                0,
            )
            archive.write_bytes(
                header
                + struct.pack("<IHH", offset, 1, 0)
                + record
                + struct.pack("<IHH", 0, len(payload), len(payload))
                + payload
            )
        elif suffix == "rar":
            subprocess.run(
                ["rar", "a", "-inul", archive, data.name], cwd=base, check=True
            )
        elif suffix == "7z":
            subprocess.run(
                ["7z", "a", archive, data.name],
                cwd=base,
                check=True,
                stdout=subprocess.DEVNULL,
            )
        else:
            archive.write_bytes(setup.read_bytes())
            with zipfile.ZipFile(archive, "a") as package:
                package.write(data, data.name)
        receipt = rpc("install_local", path=str(archive))
        assert (
            not receipt["installer"]
            and (game / data.name).read_bytes() == data.read_bytes()
        ), receipt
        rpc("uninstall_patch", patch_id=receipt["patch_id"])
        assert (game / data.name).read_bytes() == b"original"
        (game / data.name).write_bytes(data.read_bytes())
        detect(archive)
        (game / data.name).write_bytes(b"original")
        print(suffix, "detection, overlay and rollback passed")
    marker = game / "installed.dat"
    rules = {"installed_sha256": {"installed.dat": hashlib.sha256(b"ok").hexdigest()}}
    for automatic in (False, True):
        source = base / "inno.exe"
        source.write_bytes(setup.read_bytes() + b"Inno Setup Setup Data (6.2.2)")
        item = rpc("install_local", path=str(source), install_rules=rules)
        patch = item["patch_id"]
        exe = game / item["installer"]
        assert not rpc("delete_installer", patch_id=patch) and exe.exists()
        marker.write_bytes(b"ok")
        if automatic:
            (base / "config.json").write_text(json.dumps({
                "steam_root_override": str(steam), "delete_verified_installers": True
            }))
            rpc("launch_installer", patch_id=patch)
            args.unlink()
        else:
            assert rpc("delete_installer", patch_id=patch)
        status = rpc("scan_library")["games"][0]["installed_patches"][0]
        assert status["installer_verified"] and not status["receipt"]["files"]
        assert source.exists() and not exe.exists() and marker.read_bytes() == b"ok"
        rpc("uninstall_patch", patch_id=patch)
        marker.unlink()
    print("Verified installer cleanup, retained source and tracking passed")
    bundle = base / "bundle.zip"
    with zipfile.ZipFile(bundle, "w") as package:
        package.write(setup, "setup.exe")
        package.write(data, "setup.bin")
    # Installer selection depends on the engine, not the game or publisher.
    dest = "Z:" + str(game).replace("/", "\\")
    for kind, signature, flags in [
        ("factory", "Setup Factory Runtime".encode("utf-16-le"), ["/S", "/W"]),
        ("inno", b"Inno Setup Setup Data (6.2.2)", ["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/SP-", "/DIR=" + dest]),
        ("nsis", b"\xef\xbe\xad\xdeNullsoftInst", ["/S", "/D=" + dest]),
    ]:
        installer = base / (kind + ".exe")
        installer.write_bytes(setup.read_bytes().ljust(1404142, b"\0") + signature)
        item = rpc("install_local", path=str(installer))
        rpc("launch_installer", patch_id=item["patch_id"])
        assert args.read_text().splitlines()[4:] == flags
        if kind == "factory":
            helper = base / "installer.exe"
            helper.touch()
            prompt = base / "setup prompt"
            prompt.mkdir()
            flatpak = base / "flatpak"
            launcher.rename(flatpak)
            previous_path = env["PATH"]
            env.update(PATH=str(base), PATCHVAULT_PROMPT=str(prompt))
            try:
                rpc("launch_installer", patch_id=item["patch_id"])
                command = (base / "flatpak.args").read_text().splitlines()
                assert command[2:5] == [
                    f"--filesystem={helper}:ro", f"--filesystem={prompt}",
                    "com.github.Matoking.protontricks",
                ]
                assert command[8] == str(helper) and command[-1] == str(prompt)
            finally:
                flatpak.rename(launcher)
                env["PATH"] = previous_path
                del env["PATCHVAULT_PROMPT"]
        args.unlink()
        rpc("launch_installer", patch_id=item["patch_id"], manual=True)
        assert args.read_text().splitlines()[-1].endswith(installer.name)
        args.unlink()
        rpc("uninstall_patch", patch_id=item["patch_id"])
        print(kind, "background flags and manual override passed")
    visual = base / "vpatch.exe"
    visual.write_bytes(
        setup.read_bytes() + "Created with Visual Patch".encode("utf-16-le")
    )
    finder = base / "finder.zip"
    with zipfile.ZipFile(finder, "w") as package:
        package.write(setup, "Game-Setup.exe")
        package.writestr("__MACOSX/._Game-Setup.exe", b"\x00\x05\x16\x07")
    for payload in [setup, bundle, visual, finder]:
        marker = game / "installed.dat"
        receipt = rpc(
            "install_local",
            path=str(payload),
            install_rules={
                "installed_sha256": {"installed.dat": hashlib.sha256(b"ok").hexdigest()}
            },
        )
        exe = game / receipt["installer"]
        assert (
            exe.read_bytes() == (visual if payload == visual else setup).read_bytes()
            and not args.exists()
        )
        assert (exe.parent == game) == (payload == visual)
        if payload == finder:
            assert exe.name == "Game-Setup.exe" and not (exe.parent / "__MACOSX").exists()
        if payload == bundle:
            assert (exe.parent / "setup.bin").read_bytes() == data.read_bytes()
        assert not rpc("scan_library")["games"][0]["installed_patches"][0][
            "installer_verified"
        ]
        rpc("launch_installer", patch_id=receipt["patch_id"])
        assert args.read_text().splitlines() == [
            "--no-term",
            "--appid",
            "123",
            str(exe),
        ]
        args.unlink()
        flatpak = base / "flatpak"
        launcher.rename(flatpak)
        previous_path = env["PATH"]
        env["PATH"] = str(base)
        try:
            rpc("launch_installer", patch_id=receipt["patch_id"])
            assert (base / "flatpak.args").read_text().splitlines() == [
                "run", "--command=protontricks-launch", "com.github.Matoking.protontricks",
                "--no-term", "--appid", "123", str(exe),
            ]
        finally:
            env["PATH"] = previous_path
            flatpak.rename(launcher)
        marker.write_bytes(b"ok")
        assert rpc("scan_library")["games"][0]["installed_patches"][0][
            "installer_verified"
        ]
        exe.write_bytes(b"tampered")
        rpc("launch_installer", fail=True, patch_id=receipt["patch_id"])
        assert not args.exists()
        rpc("uninstall_patch", patch_id=receipt["patch_id"])
        assert marker.read_bytes() == b"ok" and not exe.exists()
        detect(payload, receipt["install_rules"])
        marker.unlink()
        print(
            payload.name,
            "staging, launch arguments, verification and tamper rejection passed",
        )


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as tmp:
        check(Path(tmp))
