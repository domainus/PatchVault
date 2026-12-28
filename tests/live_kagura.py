"""Opt-in publisher metadata audit. Read at most 4 KiB per release, never launch files."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import sys
from urllib.parse import quote
from urllib.request import Request, urlopen

INDEX = Path(__file__).resolve().parents[1] / "core/src/kagura.tsv"
HOST = "https://kaguraserver.com/KaguraGames/EN/patch/"


def inspect(line):
    appid, size, path = line.split("\t")
    url = HOST + quote(path)
    request = Request(url, headers={
        "User-Agent": "OpenAI File Downloader, XaiImageApiFetch/1.0",
        "Range": "bytes=0-4095",
    })
    try:
        with urlopen(request, timeout=10) as response:
            if response.url != url or response.status != 206:
                return f"{appid}: unexpected redirect or range response"
            if response.headers.get("Content-Range") != "bytes 0-4095/" + size:
                return f"{appid}: remote file size changed"
            header = response.read(4096)
    except OSError as error:
        return f"{appid}: {error}"
    offset = int.from_bytes(header[60:64], "little")
    if path.endswith(".exe") and header[:2] == b"MZ" and header[offset:offset+4] == b"PE\0\0":
        return None
    if path.endswith(".zip") and header[:4] == b"PK\x03\x04":
        return None
    return f"{appid}: unexpected file header"


if __name__ == "__main__":
    selected = set(sys.argv[1:])
    rows = [row for row in INDEX.read_text().splitlines() if not selected or row.split("\t")[0] in selected]
    if selected and len(rows) != len(selected):
        sys.exit("Unknown Steam AppID")
    with ThreadPoolExecutor(max_workers=3) as workers:
        failures = list(filter(None, workers.map(inspect, rows)))
    print(f"{len(rows) - len(failures)} of {len(rows)} headers and file sizes match")
    if failures:
        sys.exit("\n".join(failures))
