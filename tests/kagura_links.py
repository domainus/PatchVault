"""Offline tests for verified Kagura publisher links."""
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "plugins/decky"))
from kagura import mirror, product


class KaguraLinks(unittest.TestCase):
    def test_yoru_short_download_name(self):
        title = "Yoru ga Kuru! -Square of the Moon- Remastered"
        url = "https://kaguraserver.com/KaguraGames/EN/patch/Yoru%20ga%20Kuru/Yoru%20ga%20Kuru%20EN%20Patch%20v1.05.exe"
        self.assertTrue(product(title).endswith("/yoru-ga-kuru-square-of-the-moon-remastered-patch/"))
        self.assertTrue(mirror(title, url))
        self.assertFalse(mirror(title + " Demo", url))
        self.assertFalse(mirror(title, url.replace("Kuru/", "Kuru2/")))
        self.assertFalse(mirror(title, url.replace("Kuru%20EN", "Kuru%202%20EN")))

    def test_product_and_mirror(self):
        title = "Blue Moon"
        self.assertEqual(product(title), "https://www.kaguragames.com/product/blue-moon-patch/")
        url = "https://kaguraserver.com/KaguraGames/EN/patch/Blue%20Moon/Blue%20Moon%20EN%20Patch%20v1.03.exe"
        self.assertTrue(mirror(title, url))
        for other in [
            url.replace("https:", "http:"),
            url.replace(".com", ".com.example.org"),
            url.replace("/EN/", "/JP/"),
            url.replace("Moon/", "Moon2/"),
            url.replace("Moon%20EN", "Moon%202%20EN"),
            url.replace(".exe", ".exe.zip"),
            url + "?other=1",
        ]:
            self.assertFalse(mirror(title, other))


if __name__ == "__main__":
    unittest.main()
