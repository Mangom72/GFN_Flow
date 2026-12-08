"""Shortcut rules: app-wide keys may be left unset; macros get per-game keys that never take
an app-wide key; the keyboard hook only claims a macro key in that macro's focused GFN game."""
import json
from pathlib import Path
import re
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

from detection import login
from macro_library import MacroLibrary, new_macro, validate
from preferences import DEFAULT_SHORTCUTS, Preferences, shortcut_chord, shortcut_error


def macro(game='Demo', name='Open map', shortcut=''):
    item = new_macro('normal')
    item.update(name=name, game=game, title_re=game, steps=['key:M'], shortcut=shortcut)
    return item


class ShortcutPreferenceTests(unittest.TestCase):
    def test_actions_other_than_open_may_be_unset_and_unset_keys_never_clash(self):
        self.assertEqual(DEFAULT_SHORTCUTS['afk'], '')
        self.assertIsNotNone(shortcut_error('picker', ''))
        for action in ('vpn', 'afk', 'hotspot'):
            self.assertIsNone(shortcut_error(action, ''))
        self.assertTrue(Preferences.valid('shortcuts', dict(picker='F9', vpn='', afk='', hotspot='')))
        self.assertFalse(Preferences.valid('shortcuts', dict(picker='', vpn='F10', afk='', hotspot='F12')))
        self.assertFalse(Preferences.valid('shortcuts', dict(picker='F9', vpn='F8', afk='F8', hotspot='F12')))

    def test_f12_is_for_hook_watched_keys_only(self):
        self.assertIsNone(shortcut_error('hotspot', 'F12'))
        self.assertIsNone(shortcut_error('macro', 'Shift+F12'))
        self.assertIn('reserves F12', shortcut_error('afk', 'F12'))

    def test_saved_shortcuts_from_before_anti_afk_keep_their_keys(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'settings.json'
            path.write_text(json.dumps({'shortcuts': dict(picker='Ctrl+F5', vpn='F7', hotspot='F12')}))
            self.assertEqual(Preferences(path).data['shortcuts'],
                             dict(picker='Ctrl+F5', vpn='F7', afk='', hotspot='F12'))


class MacroShortcutLibraryTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.library = MacroLibrary(Path(directory.name) / 'library.json')
        self.library.reserved_shortcuts = lambda: {'F9', 'F10', 'F12'}

    def test_shortcut_is_validated_and_saved(self):
        with self.assertRaisesRegex(ValueError, 'F1–F12'):
            validate(macro(shortcut='Q'))
        saved = self.library.put(macro(shortcut='Ctrl+F5'))
        self.assertEqual(MacroLibrary(self.library.path).get(saved['id'])['shortcut'], 'Ctrl+F5')
        self.assertEqual(new_macro()['shortcut'], '')

    def test_same_game_must_differ_other_games_may_share(self):
        self.library.put(macro(shortcut='F5'))
        with self.assertRaisesRegex(ValueError, 'Open map'):
            self.library.put(macro(name='Jump', shortcut='F5'))
        self.library.put(macro(game='Other', shortcut='F5'))
        self.assertEqual(len(self.library.macros), 2)

    def test_app_wide_keys_are_off_limits(self):
        with self.assertRaisesRegex(ValueError, 'app shortcut'):
            self.library.put(macro(shortcut='F9'))

    def test_duplicate_and_restore_never_create_a_clash(self):
        first = self.library.put(macro(shortcut='F5'))
        copy = self.library.duplicate(first['id'])
        self.assertEqual(copy['shortcut'], '')
        self.library.delete(first['id'])
        self.library.put(macro(name='Replacement', shortcut='F5'))
        self.library.restore(first['id'])
        self.assertEqual(self.library.get(first['id'])['shortcut'], '')

    def test_listeners_hear_every_save(self):
        heard = Mock()
        self.library.listeners.append(heard)
        self.library.put(macro(shortcut='F5'))
        heard.assert_called_once_with()


@unittest.skipUnless(sys.platform == 'win32', 'Windows keyboard hook')
class MacroKeyHookTests(unittest.TestCase):
    def hotkeys(self, **picker):
        from windows_host import Hotkeys
        state = {**dict(busy=False, recorder=None, pending_record=None), **picker}
        fake = SimpleNamespace(capturing=False, picker=SimpleNamespace(**state), macro_chords={
            shortcut_chord('F5'): [(re.compile('Demo', re.I), 'demo-map'), (re.compile('Other', re.I), 'other-map')]})
        return fake, Hotkeys.macro_target

    def target(self, title='Demo', modifiers=0, gfn=True, **picker):
        fake, macro_target = self.hotkeys(**picker)
        window = login.Window('1a2b.7', title, 'GeForceNOW', 0, 0, 1280, 720)
        with (patch('windows_host.keyboard_modifiers', return_value=modifiers),
              patch('windows_input.active_window', return_value=window),
              patch.object(login, 'is_gfn_session', return_value=gfn)):
            return macro_target(fake, 0x74)

    def test_claims_the_key_only_for_the_focused_games_macro(self):
        self.assertEqual(self.target(), (['demo-map'], '1a2b.7'))
        self.assertEqual(self.target('Other game'), (['other-map'], '1a2b.7'))

    def test_passes_the_key_through_otherwise(self):
        self.assertIsNone(self.target('Third game'))
        self.assertIsNone(self.target(gfn=False))
        self.assertIsNone(self.target(modifiers=2))
        self.assertIsNone(self.target(busy=True))
        self.assertIsNone(self.target(recorder=object()))


class PickerMacroShortcutTests(unittest.TestCase):
    def setUp(self):
        from auto_macro import Picker
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        profile = login.Profile('Demo', 'Demo', '', '', 1920, 1080, [])
        self.library = MacroLibrary(Path(directory.name) / 'library.json')
        with patch.object(login, 'load_profiles', return_value=({}, [profile])):
            self.picker = Picker(preview=True, library=self.library)
        self.addCleanup(self.picker.window.destroy)

    def test_app_shortcuts_are_reserved_for_macros(self):
        self.assertIn('F9', self.library.reserved_shortcuts())
        with self.assertRaisesRegex(ValueError, 'app shortcut'):
            self.library.put(macro(shortcut='F9'))

    def test_hook_table_lists_enabled_visible_macro_keys(self):
        self.picker.hotkeys = SimpleNamespace(macro_chords={}, shortcuts=self.picker.preferences.data['shortcuts'])
        self.library.listeners.append(self.picker.refresh_macro_shortcuts)
        shown = self.library.put(macro(shortcut='F5'))
        off = macro(name='Off', shortcut='F6')
        off['enabled'] = False
        self.library.put(off)
        self.assertEqual(list(self.picker.hotkeys.macro_chords), [shortcut_chord('F5')])
        [(pattern, identity)] = self.picker.hotkeys.macro_chords[shortcut_chord('F5')]
        self.assertEqual(identity, shown['id'])

    def test_key_runs_the_macro_for_the_focused_game_only(self):
        saved = self.library.put(macro(shortcut='F5'))
        window = login.Window('1a2b.7', 'Demo', 'GeForceNOW', 0, 0, 1280, 720)
        self.picker.scan = lambda: None
        self.picker.sessions.select = lambda active: (active, None)
        with (patch.object(login, 'active_window', return_value=window),
              patch.object(login, 'is_gfn_session', return_value=True),
              patch.object(self.picker, 'run_macro') as run):
            self.picker.run_shortcut_macro([saved['id']], '1a2b.7')
            run.assert_called_once_with(self.library.get(saved['id']))
            run.reset_mock()
            self.picker.run_shortcut_macro([saved['id']], 'another-window')
            self.picker.busy = True
            self.picker.run_shortcut_macro([saved['id']], '1a2b.7')
            run.assert_not_called()


if __name__ == '__main__':
    unittest.main()
