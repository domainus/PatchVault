"""Exercise the Decky dependency check without changing local Flatpaks."""
from pathlib import Path
import sys
import unittest
from unittest.mock import AsyncMock, call, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "plugins/decky"))
with patch.dict(sys.modules, decky=object()):
    from main import Plugin, shutil


FIREFOX = "org.mozilla.firefox"
PROTONTRICKS = "com.github.Matoking.protontricks"


class Dependencies(unittest.IsolatedAsyncioTestCase):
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
