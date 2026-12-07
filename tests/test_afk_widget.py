"""Anti-AFK HUD: passive status widget and when the Windows tick shows it."""
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

from auto_macro import Picker
from detection import login
from macro_library import MacroLibrary
from ui_afk import AfkWidget


class AfkWidgetTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        profile = login.Profile('Demo', 'Demo', '', '', 1920, 1080, [])
        library = MacroLibrary(Path(directory.name) / 'library.json')
        with patch.object(login, 'load_profiles', return_value=({}, [profile])):
            self.picker = Picker(preview=True, library=library)
        self.addCleanup(self.picker.window.destroy)
        self.game = login.Window('demo', 'Demo', 'GeForceNOW', 0, 0, 1280, 720)
        self.hud = AfkWidget(self.picker)

    def test_shows_running_time_and_countdown_to_next_input(self):
        self.hud.set_state(self.game, 75, 161, False)
        self.assertTrue(self.hud.window.get_visible())
        self.assertEqual(self.hud.clock.get_text(), '01:15')
        self.assertEqual(self.hud.count.get_text(), 'Anti-AFK on')
        self.assertEqual(self.hud.latest.get_text(), 'Next input in 02:41')
        self.assertIn('F9 menu', self.hud.window.get_accessible().get_description())
        self.assertIsNone(self.hud.shortcut.get_parent())

    def test_paused_state_and_korean_text(self):
        self.picker.localizer.set_language('ko')
        self.hud.set_state(self.game, 5, -3, True)
        self.assertEqual(self.hud.count.get_text(), '자리 비움 방지 켜짐')
        self.assertEqual(self.hud.latest.get_text(), '일시 정지 · GFN 창을 선택하세요')
        self.hud.set_state(self.game, 6, 30, False)
        self.assertEqual(self.hud.latest.get_text(), '다음 입력까지 00:30')


@unittest.skipUnless(sys.platform == 'win32', 'Win32 adapters')
class AfkTickTests(unittest.TestCase):
    def picker(self, popup=False, other_hud=False):
        hud = SimpleNamespace(window=SimpleNamespace(get_visible=lambda: other_hud))
        return SimpleNamespace(window=SimpleNamespace(get_visible=lambda: popup),
                               recording_widget=None, playback_widget=hud, calibration_widget=None,
                               afk_widget=Mock())

    def run_show(self, picker, due=200, started=100, focused=True, calibrating=False):
        import windows_tools as tools
        game = tools.login.Window('game', 'Demo', 'GeForceNOW', 0, 0, 1280, 720)
        with (patch.object(tools, '_afk_due', due), patch.object(tools, '_afk_started', started),
              patch.object(tools.login, 'is_gfn_session', return_value=focused),
              patch.object(tools, 'all_windows', return_value=[game])):
            tools.show_afk(picker, game, 120, calibrating)
        return game

    def test_shown_with_running_time_and_countdown_while_active(self):
        picker = self.picker()
        game = self.run_show(picker)
        picker.afk_widget.set_state.assert_called_once_with(game, 20, 80, False)

    def test_paused_flag_when_gfn_is_not_focused(self):
        picker = self.picker()
        self.run_show(picker, focused=False)
        self.assertTrue(picker.afk_widget.set_state.call_args.args[3])

    def test_hidden_when_off_or_covered(self):
        for kwargs, picker in [(dict(due=None), self.picker()), ({}, self.picker(popup=True)),
                               ({}, self.picker(other_hud=True)), (dict(calibrating=True), self.picker())]:
            self.run_show(picker, **kwargs)
            picker.afk_widget.hide.assert_called_once()
            picker.afk_widget.set_state.assert_not_called()

    def test_toggle_records_start_time(self):
        import windows_tools as tools
        with (patch.object(tools, '_afk_due', None), patch.object(tools, '_afk_started', None),
              patch.object(tools.time, 'monotonic', return_value=42)):
            tools.run_utility('gfn-anti-afk', 'toggle')
            self.assertEqual((tools._afk_due, tools._afk_started), (42, 42))
            tools.run_utility('gfn-anti-afk', 'toggle')
            self.assertEqual((tools._afk_due, tools._afk_started), (None, None))


if __name__ == '__main__':
    unittest.main()
