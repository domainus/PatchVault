"""Read a public English patch mirror from the verified Firefox product tab."""
import json
import re
import subprocess
import sys
from urllib.parse import unquote, urlsplit


def slug(text):
    return "-".join(re.findall("[a-z0-9]+", text.lower()))


def product(title):
    return f"https://www.kaguragames.com/product/{slug(title)}-patch/"


def mirror(title, url):
    parsed = urlsplit(url)
    if parsed.scheme != "https" or parsed.netloc != "kaguraserver.com" or parsed.query or parsed.fragment:
        return False
    parts = unquote(parsed.path).split("/")
    if len(parts) != 6 or parts[:4] != ["", "KaguraGames", "EN", "patch"]:
        return False
    folder, name = parts[4:]
    # Kagura omits the subtitle in both the folder and installer name.
    if slug(title) == "yoru-ga-kuru-square-of-the-moon-remastered":
        title = "Yoru ga Kuru"
    if not slug(title) or slug(folder) != slug(title) or any(c in name for c in "\\\r\n:"):
        return False
    stem, _, ext = name.rpartition(".")
    return ext.lower() == "exe" and re.fullmatch(
        re.escape(slug(title)) + r"-en-patch(-v?[0-9]+(-[0-9]+)*)?", slug(stem)
    ) is not None


def find_link(desktop, title, atspi, on_verified=None):
    links = set()

    def visit(node, verified=False, depth=0):
        if not node or depth > 35:
            return
        role = node.get_role()
        if role == atspi.Role.APPLICATION and node.get_name().lower() != "firefox":
            return
        if role == atspi.Role.DOCUMENT_WEB:
            if verified or (node.get_document_attribute_value("DocURL") or "").split("#")[0] != product(title):
                return
            verified = True
        if verified and role == atspi.Role.PAGE_TAB and node.get_name() == "Patch":
            if on_verified:
                on_verified()
            if not node.get_state_set().contains(atspi.StateType.SELECTED):
                node.do_action(0)
                return
        if verified and role == atspi.Role.LINK and node.get_name().startswith("Mirror "):
            link = node.get_hyperlink().get_uri(0)
            if link and mirror(title, link):
                links.add(link)
        for i in range(node.get_child_count()):
            visit(node.get_child_at_index(i), verified, depth + 1)

    visit(desktop)
    if len(links) == 1:
        return links.pop()
    if links:
        raise ValueError("Multiple matching installers. Choose the correct release manually.")


def main(title, window):
    import gi
    gi.require_version("Atspi", "2.0")
    from gi.repository import Atspi, GLib

    loop = GLib.MainLoop()

    hidden = False

    def return_to_steam():
        nonlocal hidden
        if hidden:
            return
        # Keep the accessible page alive while Firefox opens the patch tab.
        if window.isdecimal():
            try:
                hidden = subprocess.run(
                    ["xprop", "-id", window, "-remove", "STEAM_GAME"],
                    timeout=3, stdout=subprocess.DEVNULL
                ).returncode == 0
            except (OSError, subprocess.TimeoutExpired):
                pass  # The backend still closes the tab after reading its link.

    def inspect():
        try:
            url = find_link(Atspi.get_desktop(0), title, Atspi, return_to_steam)
        except GLib.Error:
            return True  # Firefox may replace the document during navigation.
        if not url:
            return True
        print(json.dumps(url), flush=True)
        loop.quit()
        return False

    GLib.timeout_add(400, inspect)
    GLib.timeout_add_seconds(180, loop.quit)
    loop.run()


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
