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
        self.hud.set_state(self.game, 75, 161, 'focused')
        self.assertTrue(self.hud.window.get_visible())
        self.assertEqual(self.hud.clock.get_text(), '01:15')
        self.assertEqual(self.hud.count.get_text(), 'Anti-AFK on')
        self.assertEqual(self.hud.latest.get_text(), 'Next input in 02:41')
        self.assertIn('F9 menu', self.hud.window.get_accessible().get_description())
        self.assertIsNone(self.hud.shortcut.get_parent())

    def test_running_past_an_hour_shows_hours(self):
        self.hud.set_state(self.game, 2 * 3600 + 5 * 60 + 7, 30, 'focused')
        self.assertEqual(self.hud.clock.get_text(), '2:05:07')
        self.assertIn('2:05:07', self.hud.window.get_tooltip_text())

    def test_background_state_and_korean_text(self):
        self.picker.localizer.set_language('ko')
        self.hud.set_state(self.game, 5, -3, 'background')
        self.assertEqual(self.hud.count.get_text(), '자리 비움 방지 켜짐')
        self.assertEqual(self.hud.latest.get_text(), '다음 입력까지 00:00 · 백그라운드')
        self.hud.set_state(self.game, 6, 30, 'focused')
        self.assertEqual(self.hud.latest.get_text(), '다음 입력까지 00:30')
        self.hud.set_state(self.game, 7, 30, 'paused')
        self.assertEqual(self.hud.latest.get_text(), '일시 정지 · GFN 창을 선택하세요')
        self.hud.set_state(self.game, 8, 65, 'desktop')
        self.assertEqual(self.hud.latest.get_text(), '다음 입력까지 01:05 · 다른 데스크톱')
        self.hud.set_state(self.game, 9, 65, 'elsewhere')
        self.assertEqual(self.hud.latest.get_text(), '일시 정지 · GFN이 다른 데스크톱에 있음')

    def click(self):
        from gi.repository import Gdk
        event = Gdk.Event.new(Gdk.EventType.BUTTON_RELEASE)
        event.button.button = 1
        self.assertTrue(self.hud.clicked(self.hud.clickable, event.button))

    def test_click_folds_to_the_icon_and_back_and_is_remembered(self):
        self.hud.set_state(self.game, 75, 161, 'focused')
        labels = (self.hud.clock, self.hud.count, self.hud.latest)
        self.assertTrue(all(label.get_visible() for label in labels))
        self.click()
        self.assertTrue(self.hud.compact)
        self.assertFalse(any(label.get_visible() for label in labels))
        self.assertTrue(self.hud.indicator.get_visible())
        self.assertTrue(self.picker.preferences.data['afk_compact'])
        self.assertIn('Click to show details.', self.hud.window.get_tooltip_text())
        # A fresh show (the HUD hides while the popup is open) keeps the folded size.
        self.hud.hide()
        self.hud.set_state(self.game, 80, 150, 'focused')
        self.assertFalse(any(label.get_visible() for label in labels))
        # A new widget starts folded too, then unfolds on the next click.
        again = AfkWidget(self.picker)
        again.set_state(self.game, 81, 149, 'focused')
        self.assertTrue(again.compact)
        self.click()
        self.assertFalse(self.hud.compact)
        self.assertTrue(all(label.get_visible() for label in labels))
        self.assertFalse(self.picker.preferences.data['afk_compact'])

    def test_only_left_click_toggles(self):
        from gi.repository import Gdk
        event = Gdk.Event.new(Gdk.EventType.BUTTON_RELEASE)
        event.button.button = 3
        self.assertFalse(self.hud.clicked(self.hud.clickable, event.button))
        self.assertFalse(self.hud.compact)


@unittest.skipUnless(sys.platform == 'win32', 'Win32 adapters')
class AfkTickTests(unittest.TestCase):
    def picker(self, popup=False, other_hud=False, scope='always'):
        hud = SimpleNamespace(window=SimpleNamespace(get_visible=lambda: other_hud))
        return SimpleNamespace(window=SimpleNamespace(get_visible=lambda: popup),
                               recording_widget=None, playback_widget=hud, calibration_widget=None,
                               afk_widget=Mock(), preferences=SimpleNamespace(data=dict(afk_scope=scope)))

    def run_show(self, picker, due=200, started=100, focused=True, calibrating=False, here=True, switching=False):
        import windows_tools as tools
        game = tools.login.Window('1a2b.7', 'Demo', 'GeForceNOW', 0, 0, 1280, 720)
        with (patch.object(tools, '_afk_due', due), patch.object(tools, '_afk_started', started),
              patch.object(tools, '_afk_switching', switching),
              patch.object(tools.login, 'is_gfn_session', return_value=focused),
              patch.object(tools, 'all_windows', return_value=[game]),
              patch.object(tools.desktops, 'on_current', return_value=here),
              patch.object(tools.desktops, 'keep_on_current') as self.keep):
            tools.show_afk(picker, game, 120, calibrating)
        return game

    def test_shown_with_running_time_and_countdown_while_active(self):
        picker = self.picker()
        game = self.run_show(picker)
        picker.afk_widget.set_state.assert_called_once_with(game, 20, 80, 'focused')

    def test_background_or_paused_mode_when_gfn_is_not_focused(self):
        picker = self.picker()
        self.run_show(picker, focused=False)
        self.assertEqual(picker.afk_widget.set_state.call_args.args[3], 'background')
        picker = self.picker(scope='focused')
        self.run_show(picker, focused=False)
        self.assertEqual(picker.afk_widget.set_state.call_args.args[3], 'paused')

    def test_gfn_on_another_desktop_shows_the_desktop_switch_or_a_pause(self):
        picker = self.picker()
        self.run_show(picker, focused=False, here=False)
        self.assertEqual(picker.afk_widget.set_state.call_args.args[3], 'desktop')
        picker = self.picker(scope='same_desktop')
        self.run_show(picker, focused=False, here=False)
        self.assertEqual(picker.afk_widget.set_state.call_args.args[3], 'elsewhere')
        picker = self.picker(scope='same_desktop')
        self.run_show(picker, focused=False, here=True)
        self.assertEqual(picker.afk_widget.set_state.call_args.args[3], 'background')

    def test_hud_follows_the_user_to_the_current_desktop_except_mid_switch(self):
        picker = self.picker()
        self.run_show(picker)
        self.keep.assert_called_once_with(picker.afk_widget.window)
        picker = self.picker()
        self.run_show(picker, switching=True)
        self.keep.assert_not_called()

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


@unittest.skipUnless(sys.platform == 'win32', 'Win32 adapters')
class AfkNudgeTests(unittest.TestCase):
    GAME = 0x1a2b

    def setUp(self):
        import windows_tools as tools
        self.tools = tools
        self.timers = []
        self.picker = SimpleNamespace(
            busy=False, recorder=None, pending_record=None, visual=SimpleNamespace(active=False),
            GLib=SimpleNamespace(timeout_add=lambda ms, fn: self.timers.append((ms, fn))))
        self.game = tools.login.Window(f'{self.GAME:x}.77', 'Demo', 'geforcenow', 100, 100, 1280, 720)
        self.other = tools.login.Window('9999.5', 'Notes', '', 0, 0, 800, 600)
        for name, value in [('_afk_due', 0), ('_afk_started', 0), ('_afk_switching', False)]:
            patcher = patch.object(tools, name, value)
            patcher.start()
            self.addCleanup(patcher.stop)

    def run_maybe(self, focused=False, idle=60000, now=500, games=None, here=None):
        tools = self.tools
        games = games or [self.game]
        here = games if here is None else here
        with (patch.object(tools, 'active_window', return_value=self.game if focused else self.other),
              patch.object(tools.login, 'is_gfn_session', side_effect=lambda w: w in games),
              patch.object(tools, 'input_idle_ms', return_value=idle),
              patch.object(tools, 'macro_input_active', return_value=False),
              patch.object(tools, 'all_windows', return_value=games),
              patch.object(tools, 'cursor_position', return_value=(5000, 5000)),
              patch.object(tools.desktops, 'on_current',
                           side_effect=lambda hwnd: any(tools.hwnd_of(g) == hwnd for g in here)),
              patch.object(tools, '_desktop_nudge') as self.desktop,
              patch.object(tools, '_brief_nudge') as brief,
              patch.object(tools, '_nudge_in_place') as in_place):
            tools.maybe_afk(self.picker, now)
        return brief, in_place

    def test_user_playing_in_gfn_resets_the_timer_without_any_nudge(self):
        brief, in_place = self.run_maybe(focused=True, idle=200)
        self.assertEqual(self.tools._afk_due, 500 + self.tools.AFK_INTERVAL)
        brief.assert_not_called()
        in_place.assert_not_called()

    def test_busy_or_typing_elsewhere_retries_soon_instead_of_switching(self):
        self.picker.busy = True
        brief, _ = self.run_maybe()
        self.assertEqual(self.tools._afk_due, 500 + self.tools.AFK_RETRY)
        brief.assert_not_called()
        self.picker.busy = False
        self.tools._afk_due = 0
        brief, _ = self.run_maybe(idle=300)
        self.assertEqual(self.tools._afk_due, 500 + self.tools.AFK_RETRY)
        brief.assert_not_called()

    def test_background_setting_off_waits_for_gfn_focus_without_switching(self):
        self.picker.preferences = SimpleNamespace(data=dict(afk_scope='focused'))
        brief, _ = self.run_maybe()
        brief.assert_not_called()
        self.assertEqual(self.tools._afk_due, 500 + self.tools.AFK_RETRY)
        self.assertTrue(self.tools.afk_active())

    def test_gfn_on_another_desktop_is_reached_by_a_desktop_switch_when_allowed(self):
        brief, _ = self.run_maybe(here=[])
        brief.assert_not_called()
        self.desktop.assert_called_once_with(self.picker, self.game)
        self.assertEqual(self.tools._afk_due, 500 + self.tools.AFK_INTERVAL)

    def test_not_on_another_desktop_waits_instead_of_switching_desktops(self):
        self.picker.preferences = SimpleNamespace(data=dict(afk_scope='same_desktop'))
        brief, _ = self.run_maybe(here=[])
        brief.assert_not_called()
        self.desktop.assert_not_called()
        self.assertEqual(self.tools._afk_due, 500 + self.tools.AFK_RETRY)

    def test_gfn_on_this_desktop_is_preferred_over_one_elsewhere(self):
        near = self.tools.login.Window('3c4d.1', 'Demo 2', 'geforcenow', 0, 0, 1280, 720)
        brief, _ = self.run_maybe(games=[self.game, near], here=[near])
        brief.assert_called_once_with(self.picker, near, switch=True)
        self.desktop.assert_not_called()

    def desktop_nudge(self, steps=1, wander=False, arrives=True):
        tools = self.tools
        home, away, third = 'home', 'away', 'third'
        state = dict(current=home, foreground=0x9999)
        switches = []
        def switch(by):
            switches.append(by)
            state['current'] = {home: away, away: home}[state['current']] if arrives else state['current']
        def brief(picker, target, switch, restore_focus, done):
            self.assertEqual((target, switch, restore_focus), (self.game, True, False))
            if wander:
                state['current'] = third
            state['foreground'] = self.GAME
            done()
        def front(hwnd):
            state['foreground'] = hwnd
            return True
        with (patch.object(tools.desktops, 'current_desktop', side_effect=lambda: state['current']),
              patch.object(tools.desktops, 'desktop_of', return_value=away),
              patch.object(tools.desktops, 'distance_to', return_value=steps),
              patch.object(tools.desktops, 'switch_by', side_effect=switch),
              patch.object(tools.desktops, 'on_current', side_effect=lambda _h: state['current'] == away),
              patch.object(tools, 'foreground_hwnd', side_effect=lambda: state['foreground']),
              patch.object(tools, 'bring_to_front', side_effect=front),
              patch.object(tools, '_brief_nudge', side_effect=brief) as nudge,
              patch.object(tools.time, 'monotonic', side_effect=lambda: state.setdefault('clock', 0))):
            tools._desktop_nudge(self.picker, self.game)
            for _ in range(40):
                if not self.timers:
                    break
                _, callback = self.timers.pop(0)
                if callback():
                    self.timers.append((100, callback))
                state['clock'] += 1
        return state, switches, nudge

    def test_desktop_nudge_switches_over_nudges_and_comes_back_with_focus(self):
        state, switches, nudge = self.desktop_nudge(steps=-1)
        self.assertEqual(switches, [-1, 1])
        nudge.assert_called_once()
        self.assertEqual((state['current'], state['foreground']), ('home', 0x9999))
        self.assertFalse(self.tools._afk_switching)

    def test_desktop_nudge_stays_where_the_user_went_meanwhile(self):
        state, switches, _ = self.desktop_nudge(wander=True)
        self.assertEqual(switches, [1])
        self.assertEqual(state['current'], 'third')
        self.assertFalse(self.tools._afk_switching)

    def test_desktop_nudge_without_a_known_desktop_order_retries_without_keys(self):
        state, switches, nudge = self.desktop_nudge(steps=None)
        self.assertEqual(switches, [])
        nudge.assert_not_called()
        self.assertEqual(self.tools._afk_due, self.tools.AFK_RETRY)

    def test_desktop_switch_that_never_lands_gives_up_without_input(self):
        state, switches, nudge = self.desktop_nudge(arrives=False)
        nudge.assert_not_called()
        self.assertFalse(self.tools._afk_switching)

    def test_focused_gfn_with_pointer_elsewhere_nudges_without_switching_focus(self):
        brief, _ = self.run_maybe(focused=True)
        brief.assert_called_once_with(self.picker, self.game, switch=False)

    def brief(self, minimized=False, fronted=True):
        tools = self.tools
        state = dict(foreground=0x9999, cursor=(10, 20), minimized=minimized)
        def front(hwnd):
            if fronted or hwnd != self.GAME:
                state['foreground'] = hwnd
            return state['foreground'] == hwnd
        def show(hwnd, mode):
            state['minimized'] = mode == tools.SW_SHOWMINNOACTIVE
        moves = []
        def move(x, y):
            moves.append((x, y))
            state['cursor'] = (x, y)
        with (patch.object(tools, 'foreground_hwnd', side_effect=lambda: state['foreground']),
              patch.object(tools, 'bring_to_front', side_effect=front) as bring,
              patch.object(tools, 'is_minimized', side_effect=lambda _h: state['minimized']),
              patch.object(tools, 'show_window', side_effect=show) as shown,
              patch.object(tools, 'cursor_position', side_effect=lambda: state['cursor']),
              patch.object(tools, 'move_cursor', side_effect=move),
              patch.object(tools, 'as_window', return_value=self.game),
              patch.object(tools, 'macro_input_active', return_value=False),
              patch.object(tools, 'nudge_mouse') as nudge):
            tools._brief_nudge(self.picker, self.game, switch=True)
            while self.timers:
                _, callback = self.timers.pop(0)
                callback()
        return state, bring, shown, nudge, moves

    def test_background_nudge_switches_in_nudges_and_restores_everything(self):
        state, bring, shown, nudge, moves = self.brief()
        self.assertEqual([c.args for c in bring.call_args_list], [(self.GAME,), (0x9999,)])
        self.assertEqual([c.args for c in nudge.call_args_list], [(8, 0), (-8, 0)])
        self.assertEqual(moves, [(740, 460), (10, 20)])
        self.assertEqual(state['foreground'], 0x9999)
        shown.assert_not_called()
        self.assertFalse(self.tools._afk_switching)

    def test_minimized_gfn_is_restored_for_the_nudge_and_minimized_again(self):
        state, _, shown, nudge, _ = self.brief(minimized=True)
        self.assertEqual([c.args[1] for c in shown.call_args_list],
                         [self.tools.SW_RESTORE, self.tools.SW_SHOWMINNOACTIVE])
        self.assertTrue(state['minimized'])
        self.assertEqual(nudge.call_count, 2)

    def test_refused_focus_switch_retries_later_without_input(self):
        with patch.object(self.tools.time, 'monotonic', return_value=900):
            state, _, _, nudge, moves = self.brief(fronted=False)
        nudge.assert_not_called()
        self.assertEqual(moves, [])
        self.assertEqual(state['foreground'], 0x9999)
        self.assertEqual(self.tools._afk_due, 900 + self.tools.AFK_RETRY)


if __name__ == '__main__':
    unittest.main()
