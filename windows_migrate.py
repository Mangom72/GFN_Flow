"""Initialize the Windows data directory from verified backup files."""
import configparser
import json
import os
from pathlib import Path
import re
import sys

from macro_library import MacroLibrary, read_library
from windows_host import CONFIG
from windows_input import credential


def main(reference, baseline):
    legacy = read_library(json.loads((reference / 'linux-library.json').read_text(encoding='utf-8')))
    old_directory = Path(os.environ['APPDATA']) / 'MacroStudioWindows'
    old_file = old_directory / 'library.json'
    changed = old_file.is_file() and old_file.read_bytes() != baseline.read_bytes()
    data = read_library(json.loads(old_file.read_text(encoding='utf-8-sig'))) if changed else legacy
    if changed:
        known = {macro['id'] for macro in data['macros'] + data['trash']}
        data['trash'].extend(macro for macro in legacy['trash'] if macro['id'] not in known)
    parser = configparser.ConfigParser(interpolation=None)
    parser.optionxform = str
    original = configparser.ConfigParser(interpolation=None, strict=False)
    original.optionxform = str
    original.read(reference / 'linux-profiles.ini', encoding='utf-16')
    parser['global'] = {key: original['global'].get(key, default)
                        for key, default in [('TypeDelay', '20'), ('StepDelay', '15')]}
    legacy_ids = {macro['source_profile']: macro['id'] for macro in legacy['macros'] if macro['source_profile']}
    for name in original.sections():
        if name == 'global':
            continue
        source = original[name]
        identity = legacy_ids.get(name)
        parser[name] = dict(TitleRe=source['TitleRe'], RefWidth=source.get('RefWidth', '1920'),
                            RefHeight=source.get('RefHeight', '1080'), Steps=source['Steps'],
                            User='', CredKey='old-password.' + identity if identity else 'legacy.' + str(len(parser)))
    for macro in data['macros'] + data['trash']:
        identity = macro['id']
        exists = (re.fullmatch(r'[A-Za-z0-9_-]{1,100}', identity)
                  and credential('MacroStudioWindows/' + identity, account=True, optional=True) is not None)
        macro['user'] = ''
        macro['account_key'] = 'old-account.' + identity if exists else ''
        macro['credential_key'] = 'old-password.' + identity if exists else ''

    CONFIG.mkdir(parents=True, exist_ok=True)
    profiles = CONFIG / 'profiles.ini'
    if not profiles.exists():
        with profiles.open('x', encoding='utf-16') as stream:
            parser.write(stream, space_around_delimiters=False)
    if not (CONFIG / 'library.json').exists():
        MacroLibrary.atomic_write(CONFIG / 'library.json', data)
    settings = CONFIG / 'settings.json'
    if not settings.exists() and (old_directory / 'settings.json').exists():
        old_settings = json.loads((old_directory / 'settings.json').read_text(encoding='utf-8-sig'))
        MacroLibrary.atomic_write(settings, {key: old_settings[key] for key in ('language', 'size', 'animations')
                                             if key in old_settings})
    print(f'Validated migration: {len(data["macros"])} macros, {len(data["trash"])} archived.')


if __name__ == '__main__':
    main(Path(sys.argv[1]), Path(sys.argv[2]))
