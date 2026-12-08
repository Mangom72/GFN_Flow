"""Native tray menu: what it offers and that the chosen item runs after the menu closes."""
import sys
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

if sys.platform == 'win32':
    import windows_tray as tray


class FakeNative:
    def __init__(self, choose):
        self.choose = choose
        self.shown = None

    def show(self, entries):
        self.shown = entries
        return self.choose(entries) if callable(self.choose) else self.choose


@unittest.skipUnless(sys.platform == 'win32', 'Windows tray menu')
class TrayMenuTests(unittest.TestCase):
    def setUp(self):
        self.idle = []
        self.visible = False
        self.picker = SimpleNamespace(
            tr=lambda text: {'Exit': '종료'}.get(text, text), busy=False, recorder=None, vpn_testing=False,
            window=SimpleNamespace(get_visible=lambda: self.visible),
            tool_status=dict(afk=False, vpn=True),
            shortcut_name=lambda action: dict(picker='F9', vpn='F10', afk='', hotspot='F12')[action],
            toggle=Mock(), close=Mock(), open=Mock(), manage=Mock(), tray_settings=Mock(),
            afk_action=Mock(), vpn_action=Mock(), hotspot_action=Mock(), shutdown=Mock(),
            GLib=SimpleNamespace(idle_add=lambda callback: self.idle.append(callback)))

    def labels(self, gfn_windows=True):
        return [item and item.label for item in tray.menu_items(self.picker, gfn_windows)]

    def test_offers_every_tray_action_with_state_and_shortcuts(self):
        self.assertEqual(self.labels(), ['Open GFN Flow', 'Macro Studio', 'Settings', None, 'Anti-AFK',
                                         'VPN', 'Mobile Hotspot', None, '종료'])
        rows = tray.entries(tray.menu_items(self.picker, True))
        self.assertEqual(rows[0], ('Open GFN Flow\tF9', 0, True))
        self.assertEqual(rows[4], ('Anti-AFK', 0, False))
        self.assertEqual(rows[5], ('VPN\tF10', tray.MF_CHECKED, False))
        self.assertEqual(rows[6], ('Mobile Hotspot\tF12', 0, False))
        self.assertEqual(rows[3], (None, 0, False))

    def test_unavailable_items_are_greyed(self):
        self.picker.tool_status = dict(afk=None, vpn=None)
        rows = tray.entries(tray.menu_items(self.picker, True))
        self.assertEqual(rows[4][1], tray.MF_GRAYED)
        self.assertEqual(rows[5][1], tray.MF_GRAYED)
        self.picker.tool_status = dict(afk=False, vpn=False)
        self.assertEqual(tray.entries(tray.menu_items(self.picker, False))[4][1], tray.MF_GRAYED)
        self.picker.tool_status = dict(afk=True, vpn=False)
        self.assertEqual(tray.entries(tray.menu_items(self.picker, False))[4][1], tray.MF_CHECKED)

    def test_first_item_does_what_its_label_said_even_after_the_popup_lost_focus(self):
        self.visible = True
        items = tray.menu_items(self.picker, True)
        self.assertEqual(items[0].label, 'Hide GFN Flow')
        self.visible = False  # The menu took focus and the popup hid itself.
        items[0].action()
        self.picker.close.assert_called_once()
        self.picker.open.assert_not_called()
        tray.menu_items(self.picker, True)[0].action()
        self.picker.open.assert_called_once_with(auto=False)
        self.picker.busy = True
        tray.menu_items(self.picker, True)[0].action()
        self.picker.toggle.assert_called_once()

    def test_chosen_item_runs_on_the_main_loop_after_the_menu_closes(self):
        native = FakeNative(lambda entries: next(i for i, row in enumerate(entries, 1) if row[0] == 'VPN\tF10'))
        with (patch('windows_input.all_windows', return_value=[object()]),
              patch('windows_tools.afk_active', return_value=False)):
            item = tray.popup(self.picker, native)
        self.assertEqual(item.label, 'VPN')
        self.picker.vpn_action.assert_not_called()
        self.assertEqual(len(self.idle), 1)
        self.assertFalse(self.idle[0]())
        self.picker.vpn_action.assert_called_once()

    def test_dismissed_or_greyed_choice_runs_nothing(self):
        with (patch('windows_input.all_windows', return_value=[]),
              patch('windows_tools.afk_active', return_value=False)):
            self.assertIsNone(tray.popup(self.picker, FakeNative(0)))
            self.picker.tool_status = dict(afk=False, vpn=None)
            item = tray.popup(self.picker, FakeNative(6))
        self.assertEqual(item.label, 'VPN')
        self.assertEqual(self.idle, [])

    def test_anti_afk_shows_its_shortcut_and_live_state(self):
        self.picker.shortcut_name = lambda action: dict(picker='F9', vpn='', afk='Ctrl+F7', hotspot='')[action]
        rows = tray.entries(tray.menu_items(self.picker, True, afk=True))
        self.assertEqual(rows[4], ('Anti-AFK\tCtrl+F7', tray.MF_CHECKED, False))
        self.assertEqual(rows[5][0], 'VPN')
        self.assertEqual(rows[6][0], 'Mobile Hotspot')

    def test_ampersands_are_shown_literally(self):
        self.picker.tr = lambda text: 'R&D' if text == 'Settings' else text
        self.assertEqual(tray.entries(tray.menu_items(self.picker, True))[2][0], 'R&&D')


if __name__ == '__main__':
    unittest.main()
