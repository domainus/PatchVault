import asyncio
import json
import os
import shutil
import tempfile
from pathlib import Path
from urllib.parse import urlsplit
from typing import Any, Dict, Optional

import decky


DEPENDENCIES = {
    "Firefox": "org.mozilla.firefox",
    "Protontricks": "com.github.Matoking.protontricks",
}


class Plugin:
    """Thin Decky Loader backend delegating all patcher work to `patchvault-core`."""

    def _core_binary(self) -> str:
        plugin_dir = Path(decky.DECKY_PLUGIN_DIR)
        candidates = [
            plugin_dir / "bin" / "patchvault-core",
            plugin_dir / "patchvault-core",
            plugin_dir.parent.parent / "target" / "release" / "patchvault-core",
        ]
        for candidate in candidates:
            if candidate.is_file():
                # Ensure executable bit after zip extraction on SteamOS.
                try:
                    os.chmod(candidate, candidate.stat().st_mode | 0o111)
                except OSError:
                    pass
                return str(candidate)
        found = shutil.which("patchvault-core")
        if found:
            return found
        raise RuntimeError(
            "patchvault-core binary not found. Place it in plugins/decky/bin/patchvault-core."
        )

    def _data_dir(self) -> str:
        settings_dir = Path(decky.DECKY_PLUGIN_SETTINGS_DIR)
        settings_dir.mkdir(parents=True, exist_ok=True)
        return str(settings_dir)

    def _session_env(self):
        env = os.environ.copy()
        if getattr(decky, "DECKY_USER_HOME", None):
            env["HOME"] = decky.DECKY_USER_HOME
        runtime = Path("/run/user") / str(os.getuid())
        if runtime.is_dir():
            env.setdefault("XDG_RUNTIME_DIR", str(runtime))
            env.setdefault("DBUS_SESSION_BUS_ADDRESS", f"unix:path={runtime}/bus")
            if (runtime / "gamescope-0").exists():
                env.setdefault("DISPLAY", ":0")
        return env

    async def _flatpak(self, *args: str) -> str:
        if not shutil.which("flatpak") or os.geteuid() == 0:
            raise RuntimeError("PatchVault needs Flatpak running as your Steam user.")
        proc = await asyncio.create_subprocess_exec(
            "flatpak", *args, env=self._session_env(), stdin=asyncio.subprocess.DEVNULL,
            stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE,
        )
        stdout, stderr = await proc.communicate()
        if proc.returncode:
            detail = stderr.decode(errors="replace").strip()[-300:]
            raise RuntimeError(detail or "Flatpak failed. Check your connection and available storage.")
        return stdout.decode(errors="replace")

    async def missing_dependencies(self) -> list[str]:
        apps = (await self._flatpak("list", "--app", "--columns=application")).splitlines()
        return [name for name, app in DEPENDENCIES.items() if app not in apps
                and not (name == "Protontricks" and shutil.which("protontricks-launch"))]

    async def install_dependencies(self) -> None:
        if getattr(self, "_installing_dependencies", False):
            raise RuntimeError("Dependency installation is already running.")
        self._installing_dependencies = True
        try:
            missing = await self.missing_dependencies()
            if not missing:
                return
            await self._flatpak("remote-add", "--user", "--if-not-exists", "flathub",
                                "https://dl.flathub.org/repo/flathub.flatpakrepo")
            await self._flatpak("install", "--user", "--noninteractive", "-y", "flathub",
                                *(DEPENDENCIES[name] for name in missing))
            remaining = await self.missing_dependencies()
            if remaining:
                raise RuntimeError("Still missing " + " and ".join(remaining) + ". Try again.")
        finally:
            self._installing_dependencies = False

    async def open_publisher(self, url: str) -> bool:
        return bool(await self._open_window(url))

    async def _open_window(self, url: str):
        """In Gaming Mode Steam's external URL handler can silently do nothing."""
        page = urlsplit(url)
        if page.scheme != "https" or not page.hostname or page.username or page.password:
            raise ValueError("Use an HTTPS publisher link.")
        env = self._session_env()
        runtime = Path(env.get("XDG_RUNTIME_DIR", "/nonexistent"))
        if not (runtime / "gamescope-0").exists() or os.geteuid() == 0:
            return False
        if not all(shutil.which(tool) for tool in ("flatpak", "xdotool", "xprop")):
            return False

        async def command(*args, timeout=5):
            proc = await asyncio.create_subprocess_exec(
                *args, env=env, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.DEVNULL
            )
            try:
                output, _ = await asyncio.wait_for(proc.communicate(), timeout)
            except asyncio.TimeoutError:
                proc.kill()
                await proc.wait()
                raise RuntimeError("Browser did not open. Download the patch in Desktop Mode.")
            return proc.returncode, output.decode().strip()

        code, _ = await command("flatpak", "info", "org.mozilla.firefox")
        if code:
            return False
        search = ["--onlyvisible", "--class", "^firefox$"]
        _, existing = await command("xdotool", "search", *search)
        if existing:
            raise RuntimeError("Close Firefox, then select Open browser again.")
        bus = ("org.a11y.Bus", "/org/a11y/bus", "org.a11y.Status", "IsEnabled")
        _, previous = await command("busctl", "--user", "get-property", *bus)
        if previous == "b false":
            await command("busctl", "--user", "set-property", *bus, "b", "true")
        try:
            await asyncio.create_subprocess_exec(
                "flatpak", "run", "org.mozilla.firefox", "--new-window", url,
                env=env, stdin=asyncio.subprocess.DEVNULL, stdout=asyncio.subprocess.DEVNULL,
                stderr=asyncio.subprocess.DEVNULL, start_new_session=True,
            )
            _, window = await command("xdotool", "search", "--sync", *search, timeout=15)
            # Associate only the new Firefox window with Steam's Gaming Mode UI.
            if not window.isdecimal():
                raise RuntimeError("Could not identify the publisher window.")
            await self._first_run(window, command)
        finally:
            if previous == "b false":
                await command("busctl", "--user", "set-property", *bus, "b", "false")
        code, _ = await command("xprop", "-id", window, "-f", "STEAM_GAME", "32c", "-set", "STEAM_GAME", "769")
        if code:
            raise RuntimeError("Cannot show Firefox. Try Desktop Mode.")
        return window

    async def firefox_choice(self, session: str, answer: str) -> bool:
        prompt = getattr(self, "_firefox_prompt", None)
        if not prompt or prompt[0] != session or prompt[1].done():
            return False
        if answer not in ("continue", "review", "cancel"):
            return False
        prompt[1].set_result(answer)
        return True

    async def _first_run(self, window, command):
        import secrets
        session = None
        proc = None
        try:
            proc = await asyncio.create_subprocess_exec(
                "/usr/bin/python3", "-I", str(Path(decky.DECKY_PLUGIN_DIR) / "kagura.py"),
                "--welcome", env=self._session_env(), stdin=asyncio.subprocess.PIPE,
                stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.DEVNULL)
            line = await asyncio.wait_for(proc.stdout.readline(), 12)
            if not line:
                return
            session = secrets.token_hex(12)
            future = asyncio.get_running_loop().create_future()
            self._firefox_prompt = (session, future)
            await decky.emit("firefox_welcome", session, json.loads(line))
            try:
                answer = await asyncio.wait_for(future, 180)
            except asyncio.TimeoutError:
                answer = "cancel"
            await asyncio.wait_for(proc.communicate((answer + "\n").encode()), 6)
            if answer == "cancel":
                await command("xdotool", "windowfocus", window, "key", "--window", window, "ctrl+w")
                raise RuntimeError("Firefox setup cancelled. You can still import a patch.")
        finally:
            if session:
                self._firefox_prompt = None
                await decky.emit("firefox_closed", session)
            if proc and proc.returncode is None:
                proc.kill()
                await proc.wait()

    async def install_kagura(self, appid: int, use_browser: bool = False) -> Dict[str, Any]:
        """Only the publisher's exact product and English installer qualify."""
        library = await self.scan_library()
        game = next((g for g in library["games"] if g["appid"] == appid), None)
        if not game or game["installed_patches"]:
            raise RuntimeError("Review the installed patches before proceeding.")
        report = await self.discover_patches(appid)
        if report.get("local_conflict") or report.get("detected") or not any(
            p["publisher"] == "Kagura Games" for p in report.get("portals", [])
        ):
            raise RuntimeError("Could not verify the game and publisher.")
        if not use_browser:
            receipt = await self._rpc("install_verified_kagura", {"appid": appid})
            if not receipt:
                raise RuntimeError("No direct English download found. Use a local installer or choose Verify in Firefox.")
            return receipt
        import re
        title = report.get("kagura_title") or game["name"]
        slug = "-".join(re.findall("[a-z0-9]+", title.lower()))
        if not slug:
            raise RuntimeError("Use the publisher search for this title.")
        page = f"https://www.kaguragames.com/product/{slug}-patch/"
        env = self._session_env()
        helper = Path(decky.DECKY_PLUGIN_DIR) / "kagura.py"

        async def access(*args):
            proc = await asyncio.create_subprocess_exec(
                "busctl", "--user", args[0], "org.a11y.Bus", "/org/a11y/bus",
                "org.a11y.Status", "IsEnabled", *args[1:], env=env,
                stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.DEVNULL)
            data, _ = await proc.communicate()
            if proc.returncode:
                raise RuntimeError("Firefox accessibility unavailable. Use Open browser.")
            return data.strip()

        window = await self._open_window(page)
        if not window:
            raise RuntimeError("No direct match. Install Firefox under Patch tools or import the download.")
        previous = await access("get-property")
        try:
            if previous == b"b false":
                await access("set-property", "b", "true")
            proc = await asyncio.create_subprocess_exec(
                "/usr/bin/python3", "-I", str(helper), title, window, env=env,
                stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.DEVNULL)
            try:
                output, _ = await asyncio.wait_for(proc.communicate(), 190)
            finally:
                if proc.returncode is None:
                    proc.kill()
                    await proc.wait()
        finally:
            if previous == b"b false":
                await access("set-property", "b", "false")
        if not output:
            raise RuntimeError("No matching English installer found. Use Open browser to review the release.")
        link = json.loads(output)
        if urlsplit(link).netloc != "kaguraserver.com":
            raise RuntimeError("Unexpected publisher download host.")
        close = await asyncio.create_subprocess_exec(
            "xdotool", "windowfocus", window, "key", "ctrl+w", env=env,
            stdout=asyncio.subprocess.DEVNULL, stderr=asyncio.subprocess.DEVNULL)
        await close.wait()
        return await self.install_url(appid, link)

    async def _rpc(self, method: str, params: Optional[Dict[str, Any]] = None) -> Any:
        binary = self._core_binary()
        payload = json.dumps({"method": method, "params": params or {}}).encode("utf-8")

        env = self._session_env()
        if method == "launch_installer" and params and not params.get("manual"):
            env["PATCHVAULT_PROMPT"] = str(self._prompt)

        proc = await asyncio.create_subprocess_exec(
            binary,
            "--data-dir",
            self._data_dir(),
            "rpc",
            stdin=asyncio.subprocess.PIPE,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.PIPE,
            env=env,
        )
        stdout, stderr = await proc.communicate(payload)
        raw = stdout.decode("utf-8", errors="replace").strip()
        if not raw:
            err_msg = stderr.decode("utf-8", errors="replace").strip() or f"exit code {proc.returncode}"
            raise RuntimeError(f"patchvault-core failed ({method}): {err_msg}")

        envelope = json.loads(raw)
        if not envelope.get("ok"):
            raise RuntimeError(envelope.get("error") or f"patchvault-core error on {method}")
        return envelope.get("result")

    # ---- Lifecycle ----
    async def _main(self):
        decky.logger.info("PatchVault Decky backend initialized")

    async def _unload(self):
        decky.logger.info("PatchVault Decky backend unloaded")

    # ---- RPC Methods exposed to frontend via @decky/api callable() ----
    async def plugin_releases(self) -> Dict[str, Any]:
        return await self._rpc("plugin_releases")

    async def get_status(self) -> Dict[str, Any]:
        return await self._rpc("status")

    async def discover_patches(self, appid: int, refresh: bool = False) -> Dict[str, Any]:
        return await self._rpc("discover_patches", {"appid": appid, "refresh": refresh})

    async def scan_library(self) -> Dict[str, Any]:
        return await self._rpc("scan_library")

    async def refresh_catalog(self) -> Dict[str, Any]:
        return await self._rpc("refresh_catalog")

    async def install_patch(self, appid: int, patch_id: str) -> Dict[str, Any]:
        decky.logger.info(f"Installing patch {patch_id} for appid {appid}")
        return await self._rpc("install_patch", {"appid": appid, "patch_id": patch_id})

    async def install_url(self, appid: int, url: str) -> Dict[str, Any]:
        decky.logger.info(f"Installing patch from URL for appid {appid}")
        return await self._rpc("install_url", {"appid": appid, "url": url})

    async def recent_downloads(self, since: int = 0) -> Any:
        return await self._rpc("recent_downloads", {"since": since})

    async def install_local(self, appid: int, path: str, name: Optional[str] = None) -> Dict[str, Any]:
        decky.logger.info(f"Installing local patch {path} for appid {appid}")
        return await self._rpc("install_local", {"appid": appid, "path": path, "name": name})

    async def launch_installer(self, appid: int, patch_id: str, manual: bool = False) -> bool:
        args = {"appid": appid, "patch_id": patch_id}
        if getattr(self, "_prompt", None):
            raise RuntimeError("An installer is already running.")
        if manual:
            return await self._rpc("launch_installer", dict(args, manual=True))
        with tempfile.TemporaryDirectory(dir=self._data_dir(), prefix="setup-") as folder:
            self._prompt_appid = appid
            self._prompt = Path(folder)
            try:
                return await self._rpc("launch_installer", args)
            finally:
                self._prompt = None

    async def setup_license(self, appid: int, session: str, answer: str) -> Optional[Dict[str, str]]:
        folder = getattr(self, "_prompt", None)
        if not folder or appid != self._prompt_appid or not (folder / "license.txt").is_file():
            return None
        if (folder / "accepted").exists() or (folder / "declined").exists():
            return None
        if session == folder.name and answer in ("accepted", "declined"):
            (folder / answer).touch()
            return None
        return {"session": folder.name, "text": (folder / "license.txt").read_text(encoding="utf-16-le")}

    async def delete_installer(self, appid: int, patch_id: str) -> bool:
        if getattr(self, "_prompt", None):
            raise RuntimeError("Wait for setup to finish.")
        return await self._rpc("delete_installer", {"appid": appid, "patch_id": patch_id})

    async def uninstall_patch(self, appid: int, patch_id: str) -> Dict[str, Any]:
        decky.logger.info(f"Uninstalling patch {patch_id} for appid {appid}")
        return await self._rpc("uninstall_patch", {"appid": appid, "patch_id": patch_id})

    async def check_updates(
        self, appid: Optional[int] = None, refresh: bool = True
    ) -> Any:
        return await self._rpc("check_updates", {"appid": appid, "refresh": refresh})

    async def update_patch(self, appid: int, patch_id: str) -> Dict[str, Any]:
        decky.logger.info(f"Updating patch {patch_id} for appid {appid}")
        return await self._rpc("update_patch", {"appid": appid, "patch_id": patch_id})

    async def update_all_patches(self) -> Any:
        decky.logger.info("Updating all outdated patches")
        return await self._rpc("update_all_patches")

    async def resolve_url(self, url: str, appid: Optional[int] = None) -> Dict[str, Any]:
        return await self._rpc("resolve_url", {"url": url, "appid": appid})

    async def lookup_vndb(self, appid: Optional[int] = None, title: Optional[str] = None) -> Any:
        return await self._rpc("lookup_vndb", {"appid": appid, "title": title})

    async def search_archive_org(self, query: str, max_items: int = 5) -> Dict[str, Any]:
        return await self._rpc("search_archive_org", {"query": query, "max_items": max_items})

    async def get_sources(self) -> Dict[str, Any]:
        return await self._rpc("sources_get")

    async def update_sources(self, config: Dict[str, Any]) -> Dict[str, Any]:
        return await self._rpc("sources_update", config)

    async def add_feed(self, name: str, url: str) -> Dict[str, Any]:
        return await self._rpc("add_feed", {"name": name, "url": url})

    async def add_github_user(self, username: str, topic: Optional[str] = None) -> Dict[str, Any]:
        return await self._rpc("add_github_user", {"username": username, "topic": topic})

    async def add_github_repo(
        self, owner: str, repo: str, steam_appid: Optional[int] = None
    ) -> Dict[str, Any]:
        return await self._rpc(
            "add_github_repo",
            {"owner": owner, "repo": repo, "steam_appid": steam_appid},
        )

    async def list_accounts(self) -> Any:
        return await self._rpc("accounts_list")

    async def login_jast(self, email: str, password: str) -> Dict[str, Any]:
        # Never log password or tokens.
        decky.logger.info(f"Signing into JAST USA account ({email})")
        return await self._rpc("account_login_jast", {"email": email, "password": password})

    async def save_session(self, params: Dict[str, Any]) -> Dict[str, Any]:
        decky.logger.info(f"Saving session for provider {params.get('provider')}")
        return await self._rpc("account_save_session", params)

    async def logout_account(self, provider: str, label: Optional[str] = None) -> Dict[str, Any]:
        decky.logger.info(f"Signing out of provider {provider}")
        return await self._rpc("account_logout", {"provider": provider, "label": label})
