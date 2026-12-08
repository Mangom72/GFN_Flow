from ctypes import wintypes as w
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from preferences import Preferences, shortcut_chord


@unittest.skipUnless(sys.platform == 'win32', 'Windows RegisterHotKey integration')
class WindowsShortcutsTests(unittest.TestCase):
    def test_rebind_keeps_old_registrations_on_conflict_or_save_error(self):
        from windows_host import Hotkeys
        from windows_input import api, user

        register = api(user, 'RegisterHotKey', w.BOOL, w.HWND, w.INT, w.UINT, w.UINT)
        unregister = api(user, 'UnregisterHotKey', w.BOOL, w.HWND, w.INT)
        initial = dict(picker='Ctrl+Alt+Shift+F5', vpn='Ctrl+Alt+Shift+F6', afk='', hotspot='F12')
        changed = dict(picker='Ctrl+Alt+Shift+F7', vpn='Ctrl+Alt+Shift+F8', afk='Ctrl+Alt+Shift+F10',
                       hotspot='Ctrl+Alt+Shift+F9')
        modifiers, key = shortcut_chord(changed['vpn'])
        with TemporaryDirectory() as directory:
            prefs = Preferences(Path(directory) / 'settings.json')
            prefs.set('shortcuts', initial)
            with patch('windows_host.CALIBRATION_CHORD', (7, 0x87)):
                picker = SimpleNamespace(preferences=prefs, GLib=SimpleNamespace(idle_add=lambda *_: None))
                listener = Hotkeys(picker, {})
                try:
                    self.assertEqual(len(listener.bound), 3)
                    self.assertTrue(listener.hotspot_hook)
                    self.assertTrue(register(None, 1, modifiers, key))
                    try:
                        with self.assertRaisesRegex(ValueError, 'already in use'):
                            listener.change(changed)
                        self.assertEqual(listener.shortcuts, initial)
                        self.assertEqual(Preferences(prefs.path).data['shortcuts'], initial)
                    finally:
                        unregister(None, 1)
                    with patch.object(prefs, 'set', side_effect=OSError('disk error')):
                        with self.assertRaisesRegex(OSError, 'disk error'):
                            listener.change(changed)
                    self.assertEqual(listener.shortcuts, initial)
                    listener.change(changed)
                    self.assertEqual(Preferences(prefs.path).data['shortcuts'], changed)
                    self.assertIn(shortcut_chord(changed['picker']), listener.registered)
                    self.assertNotIn(shortcut_chord(initial['picker']), listener.registered)
                    self.assertEqual(listener.hotspot_chord, shortcut_chord(changed['hotspot']))
                    self.assertEqual(listener.bound[listener.registered[shortcut_chord(changed['afk'])]][1], 'afk')
                    unset = dict(changed, afk='', hotspot='')
                    listener.change(unset)
                    self.assertNotIn(shortcut_chord(changed['afk']), listener.registered)
                    self.assertIsNone(listener.hotspot_chord)
                    self.assertEqual(len(listener.bound), 3)
                finally:
                    listener.close()

    def test_recording_only_ignores_the_bound_chord_and_its_release(self):
        from windows_recording import InputDevices

        modifiers, key = shortcut_chord('Ctrl+F6')
        devices = InputDevices(keyboard=False, mouse=False, ignored_chords={(modifiers, key)})
        with patch('windows_recording.keyboard_modifiers', return_value=modifiers) as held:
            self.assertFalse(devices.record_shortcut_key(key, True))
            held.return_value = 0
            self.assertFalse(devices.record_shortcut_key(key, False))
            self.assertTrue(devices.record_shortcut_key(key, True))
            held.return_value = modifiers
            self.assertTrue(devices.record_shortcut_key(key, True))  # Repeat of the recorded press.
            self.assertTrue(devices.record_shortcut_key(key, False))
