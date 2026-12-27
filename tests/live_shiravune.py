"""Opt-in Linux test with an installed English Wayblazer and a Btrfs clone."""
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

core = Path(sys.argv[1]).resolve()
apps = Path(sys.argv[2]).resolve()
appid = 3196500
original = apps / 'common/EU22_Wayblazer'
files = ['APPEND11.ALF', 'APPEND11.AAI', 'Readme_EN.txt']


def digest(path):
    with path.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


with tempfile.TemporaryDirectory(dir=apps.parent) as temp:
    root = Path(temp)
    data = root / 'data'
    game = root / 'steamapps/common' / original.name
    data.mkdir()
    (data / 'config.json').write_text(json.dumps({'steam_root_override': str(root)}))
    game.parent.mkdir(parents=True)
    manifest = apps / f'appmanifest_{appid}.acf'
    assert '"english"' in manifest.read_text().lower()
    shutil.copy2(manifest, root / 'steamapps')
    subprocess.run(['cp', '-a', '--reflink=always', original, game], check=True)
    for name in files:
        if (game / name).exists():
            (game / name).unlink()

    def rpc(method, **params):
        msg = json.dumps(dict(method=method, params={'appid': appid, **params}))
        response = json.loads(subprocess.check_output(
            [core, '--data-dir', data, 'rpc'], input=msg, text=True))
        if not response['ok']:
            raise RuntimeError(response['error'])
        return response['result']

    item, = rpc('scan_library')['games']
    if Path(item['install_path']).resolve() != game or item['available_patches'] or item['installed_patches']:
        raise RuntimeError('Expected only the isolated game with no catalog or receipt')
    report = rpc('discover_patches')
    release, = [r for r in report['vndb']['adult_releases'] if r['official']
                and r['freeware'] and r['is_patch'] and r['has_ero'] and 'en' in r['languages']]
    print('Discovered', release['title'], release['official_url'], flush=True)
    receipt = rpc('install_url', url=release['official_url'])
    assert {entry['relative_path'] for entry in receipt['files']} == set(files)
    for entry in receipt['files']:
        name = entry['relative_path']
        assert digest(game / name) == entry['installed_sha256'] == digest(original / name)
    installed, = rpc('scan_library')['games'][0]['installed_patches']
    assert installed['state'] == 'healthy'
    update, = rpc('check_updates', refresh=False)
    assert not update['update_available']
    rpc('uninstall_patch', patch_id=receipt['patch_id'])
    assert not any((game / name).exists() for name in files)
    assert not rpc('scan_library')['games'][0]['installed_patches']
    print(json.dumps(dict(release=release, download=receipt['download'],
                          payload=receipt['payload_sha256'], files=receipt['files'],
                          original_matches=True, rollback=True), indent=2))
