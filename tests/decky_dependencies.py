"""Exercise the Decky dependency check without changing local Flatpaks."""
from pathlib import Path
import asyncio
import sys
import unittest
from unittest.mock import AsyncMock, call, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "plugins/decky"))
with patch.dict(sys.modules, decky=object()):
    from main import Plugin, shutil


FIREFOX = "org.mozilla.firefox"
PROTONTRICKS = "com.github.Matoking.protontricks"


class Dependencies(unittest.IsolatedAsyncioTestCase):
    async def test_firefox_requires_a_current_explicit_choice(self):
        plugin = Plugin()
        answer = asyncio.get_running_loop().create_future()
        plugin._firefox_prompt = ("active", answer)
        self.assertFalse(await plugin.firefox_choice("stale", "continue"))
        self.assertFalse(await plugin.firefox_choice("active", "unknown"))
        self.assertFalse(answer.done())
        self.assertTrue(await plugin.firefox_choice("active", "cancel"))
        self.assertFalse(await plugin.firefox_choice("active", "continue"))
        self.assertEqual(answer.result(), "cancel")

    async def test_known_installer_skips_browser(self):
        plugin = Plugin()
        plugin.scan_library = AsyncMock(return_value={"games": [
            {"appid": 1933660, "installed_patches": []}
        ]})
        plugin.discover_patches = AsyncMock(return_value={"portals": [
            {"publisher": "Kagura Games"}
        ]})
        plugin._rpc = AsyncMock(return_value={"installer": "patch.exe"})
        plugin._open_window = AsyncMock()
        self.assertEqual((await plugin.install_kagura(1933660))["installer"], "patch.exe")
        plugin._rpc.assert_awaited_once_with("install_verified_kagura", {"appid": 1933660})
        plugin._open_window.assert_not_awaited()
        plugin._rpc.return_value = None
        with self.assertRaisesRegex(RuntimeError, "No direct English download"):
            await plugin.install_kagura(1933660)
        plugin._open_window.assert_not_awaited()

    @patch.object(shutil, "which", return_value=None)
    async def test_only_missing_apps(self, _):
        for installed, missing in [("", [FIREFOX, PROTONTRICKS]), (FIREFOX, [PROTONTRICKS]),
                                   (PROTONTRICKS, [FIREFOX])]:
            with self.subTest(installed=installed):
                plugin = Plugin()
                plugin._flatpak = AsyncMock(side_effect=[installed, "", "", FIREFOX + "\n" + PROTONTRICKS])
                await plugin.install_dependencies()
                self.assertEqual(plugin._flatpak.await_args_list[2],
                                 call("install", "--user", "--noninteractive", "-y", "flathub", *missing))

    @patch.object(shutil, "which", return_value="/usr/bin/protontricks-launch")
    async def test_native_launcher_no_install(self, _):
        plugin = Plugin()
        plugin._flatpak = AsyncMock(return_value=FIREFOX)
        await plugin.install_dependencies()
        plugin._flatpak.assert_awaited_once_with("list", "--app", "--columns=application")

    @patch.object(shutil, "which", return_value=None)
    async def test_partial_install_can_retry(self, _):
        plugin = Plugin()
        plugin._flatpak = AsyncMock(side_effect=["", "", "", FIREFOX])
        with self.assertRaisesRegex(RuntimeError, "Still missing Protontricks"):
            await plugin.install_dependencies()
        plugin._flatpak = AsyncMock(return_value=FIREFOX + "\n" + PROTONTRICKS)
        await plugin.install_dependencies()
        self.assertEqual(await plugin.missing_dependencies(), [])


if __name__ == "__main__":
    unittest.main()
