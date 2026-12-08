"""Small, private app preferences, separate from macros and credentials."""
import json
import os
from pathlib import Path
import re

# '' leaves an action without a shortcut. Open / stop macros always keeps one: it also starts
# and stops recording and stops a running macro.
DEFAULT_SHORTCUTS = dict(picker='F9', vpn='F10', afk='', hotspot='F12')
REQUIRED_SHORTCUTS = ('picker',)
# These are watched by a keyboard hook (only while GFN is focused) rather than registered
# globally, so they may use F12, which Windows reserves for RegisterHotKey.
HOOK_SHORTCUTS = ('hotspot', 'macro')
SHORTCUT_MODIFIERS = (('Ctrl', 2), ('Alt', 1), ('Shift', 4))
SHORTCUT_KEYS = re.compile(r'(?:Ctrl\+)?(?:Alt\+)?(?:Shift\+)?F(?:[1-9]|1[0-2])\Z')
DEFAULTS = dict(language='en', animations=True, size='standard', f9_scope='always',
                first_f9=True, reopen_after_macro=True, afk_background=True, afk_scope='always',
                afk_compact=False,
                shortcuts=DEFAULT_SHORTCUTS)
BOOLEAN_KEYS = ('animations', 'first_f9', 'reopen_after_macro', 'afk_background', 'afk_compact')
SIZES = dict(compact=(360, 480, 520), standard=(430, 520, 600), large=(600, 600, 680))
# Where anti-AFK may act when GFN is not the active window. 'always' also switches to GFN's
# virtual desktop for a moment; 'same_desktop' only flips focus on this desktop.
AFK_SCOPES = dict(always='Always', same_desktop='Not on another desktop', focused='Only while GFN is in front')
F9_SCOPES = dict(always='Always', running='When GeForce NOW is running',
                 focused='When GeForce NOW is focused', game='When a GFN game is running')


def shortcut_chord(label):
    parts = label.split('+')
    return (sum(mask for name, mask in SHORTCUT_MODIFIERS if name in parts[:-1]),
            0x6f + int(parts[-1][1:]))


def shortcut_label(chord):
    modifiers, key = chord
    return '+'.join([name for name, mask in SHORTCUT_MODIFIERS if modifiers & mask]
                    + [f'F{key - 0x6f}'])


def shortcut_error(action, label):
    if label == '' and action not in REQUIRED_SHORTCUTS:
        return None
    if not isinstance(label, str) or not SHORTCUT_KEYS.fullmatch(label):
        return 'Choose F1–F12, with optional Ctrl, Alt or Shift.'
    if action not in HOOK_SHORTCUTS and label.split('+')[-1] == 'F12':
        return 'Windows reserves F12. It can only be used for the hotspot shortcut and macros.'
    if label == 'Alt+F4':
        return 'Alt+F4 is reserved for closing windows.'
    return None


def shortcut_duplicates(shortcuts):
    assigned = [label for label in shortcuts.values() if label]
    return len(set(assigned)) != len(assigned)


class Preferences:
    def __init__(self, path):
        self.path = Path(path)
        self.data = {**DEFAULTS, 'shortcuts': DEFAULT_SHORTCUTS.copy()}
        try:
            stored = json.loads(self.path.read_text())
            if isinstance(stored, dict):
                for key, value in stored.items():
                    if key == 'first_f9' and value in ('login', 'full', 'picker'):
                        value = value != 'picker'
                    if key == 'shortcuts' and isinstance(value, dict):
                        # Actions added later start with their default instead of resetting all keys.
                        value = {action: value.get(action, default) for action, default in DEFAULT_SHORTCUTS.items()}
                    if self.valid(key, value):
                        self.data[key] = value
                if 'afk_scope' not in stored and stored.get('afk_background') is False:
                    self.data['afk_scope'] = 'focused'  # The old switch's Off: never leave GFN focused.
        except (OSError, ValueError):
            pass

    @staticmethod
    def valid(key, value):
        return ((key == 'language' and value in ('en', 'ko'))
                or (key in BOOLEAN_KEYS and isinstance(value, bool))
                or (key == 'f9_scope' and isinstance(value, str) and value in F9_SCOPES)
                or (key == 'afk_scope' and isinstance(value, str) and value in AFK_SCOPES)
                or (key == 'size' and isinstance(value, str) and value in SIZES)
                or (key == 'shortcuts' and isinstance(value, dict) and value.keys() == DEFAULT_SHORTCUTS.keys()
                    and not any(shortcut_error(action, label) for action, label in value.items())
                    and not shortcut_duplicates(value)))

    def set(self, key, value):
        if not self.valid(key, value):
            raise ValueError('Invalid preference')
        if key == 'shortcuts':
            value = value.copy()
        updated = {**self.data, key: value}
        self.path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        temporary = self.path.with_name('.' + self.path.name + '.tmp')
        with open(temporary, 'w', encoding='utf-8', opener=lambda p, f: os.open(p, f, 0o600)) as stream:
            json.dump(updated, stream, ensure_ascii=False, indent=2)
            stream.flush()
            os.fsync(stream.fileno())
        temporary.replace(self.path)
        os.chmod(self.path, 0o600)
        self.data = updated

