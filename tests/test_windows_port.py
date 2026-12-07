import base64
from contextlib import nullcontext
import io
import json
from pathlib import Path
import sys
import threading
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch
import uuid


@unittest.skipUnless(sys.platform == 'win32', 'Win32 adapters')
class WindowsPortTests(unittest.TestCase):
    def test_login_calibration_arms_for_the_selected_game_and_saves_client_coordinates(self):
        import windows_tools as tools
        login = tools.login
        profile = login.Profile('Demo', 'Demo', '', '', 1920, 1080,
                                ['click:10,20', 'tab', 'click:40,50'])
        original = login.Window('selected', 'Demo', 'GeForceNOW', 100, 100, 1920, 1080)
        moved = login.Window('selected', 'Demo', 'GeForceNOW', 300, 200, 1920, 1080)
        other = login.Window('other', 'Other', '', 0, 0, 1920, 1080)
        picker = SimpleNamespace(legacy_profiles=[profile], scan=Mock(), render=Mock(),
                                 calibration_widget=None, calibration_error='', message='')
        with TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / 'profiles.ini'
            source.write_text('[Demo]\nRefWidth=1920\nRefHeight=1080\nSteps=click:10,20|tab|click:40,50\n',
                              encoding='utf-16')
            with (patch.object(login, 'CONFIG', source),
                  patch.object(login, 'STATE_DIR', root),
                  patch.object(login, 'CALIBRATION_STATE', root / 'calibration.json'),
                  patch.object(tools, 'all_windows', return_value=[original]),
                  patch.object(login, 'load_profiles', return_value=({}, [profile])),
                  patch.object(login, 'active_window', return_value=other) as active,
                  patch.object(login, 'cursor_position', side_effect=[(340, 240), (425, 335)])):
                tools.start_calibration(original)
                self.assertEqual(tools.calibration_progress()[:3], ('selected', 1, 2))
                active.assert_not_called()
                tools.capture_calibration(picker)
                self.assertTrue(picker.calibration_error)
                picker.render.assert_not_called()
                active.return_value = moved
                tools.capture_calibration(picker)
                self.assertEqual(tools.calibration_progress()[:3], ('selected', 2, 2))
                tools.capture_calibration(picker)
                self.assertIsNone(tools.calibration_progress())
                self.assertEqual(picker.message, 'Calibration saved.')
                self.assertIn('Steps=click:40,40|tab|click:125,135', source.read_text(encoding='utf-16'))
                picker.scan.assert_called_once()

    def test_evdev_chord_is_translated_to_win32_packets(self):
        import detection
        from windows_input import input_command
        with patch('windows_input.emit') as emit:
            input_command(['ydotool', 'key', '--key-delay', '0', '29:1', '111:1', '111:0', '29:0'])
        packets = [item.payload.keyboard for item in emit.call_args.args]
        self.assertEqual([(item.scan, item.flags) for item in packets],
                         [(29, 8), (0x53, 9), (0x53, 11), (29, 10)])

    def test_text_preserves_case_with_caps_lock_without_toggling_it(self):
        from detection import windows_input as wi

        layout = wi.get_layout(0)
        unshifted = wi.vk_key_scan('a', layout)
        shifted = wi.vk_key_scan('A', layout)
        if unshifted < 0 or shifted != (unshifted | 0x100) or unshifted & 0xff00:
            self.skipTest('The test requires a Latin keyboard layout')
        scan = wi.map_key(unshifted, 0, layout)
        for caps_lock in (False, True):
            events = []
            with (
                self.subTest(caps_lock=caps_lock),
                patch.object(wi, 'foreground', return_value=1),
                patch.object(wi, 'get_pid', return_value=0),
                patch.object(wi, 'get_layout', return_value=layout),
                patch.object(wi, 'caps_locked', return_value=caps_lock),
                patch.object(wi, 'emit', side_effect=lambda *packets: events.append(
                    tuple((item.payload.keyboard.scan, item.payload.keyboard.flags) for item in packets))),
                patch.object(wi.time, 'sleep', side_effect=events.append),
            ):
                wi.type_text('aA😀', -1 if caps_lock else 0)
                plain = [((scan, 8),), .020, ((scan, 10),), .020]
                shifted_packets = [((42, 8), (scan, 8)), .020, ((scan, 10), (42, 10)), .020]
                expected = shifted_packets + plain if caps_lock else plain + shifted_packets
                self.assertEqual(events, expected + [((0xd83d, 4),), .020, ((0xd83d, 6),),
                                                     ((0xde00, 4),), .020, ((0xde00, 6),), .020])

    def test_text_stops_before_next_character_if_game_loses_focus(self):
        from detection import windows_input as wi

        with (
            patch.object(wi, 'foreground', side_effect=[1, 1, 2]),
            patch.object(wi, 'get_pid', return_value=0),
            patch.object(wi, 'caps_locked', return_value=False),
            patch.object(wi, 'text_key', return_value=(30, False)),
            patch.object(wi, 'emit') as emit,
            patch.object(wi.time, 'sleep') as sleep,
        ):
            with self.assertRaisesRegex(wi.login.LoginError, 'focus changed'):
                wi.type_text('aa', 65)
        self.assertEqual([call.args[0].payload.keyboard.flags for call in emit.call_args_list], [8, 10])
        self.assertEqual([call.args[0] for call in sleep.call_args_list], [.020, .065])

    def test_click_matches_original_press_and_release_timing(self):
        from detection import windows_input as wi

        window = wi.login.Window('target', 'Demo', 'GeForceNOW', 0, 0, 1920, 1080)
        events = []
        with (
            patch.object(wi.login, 'verify_window', return_value=window),
            patch.object(wi.login, 'map_point', return_value=(200, 350)),
            patch.object(wi, 'pointer_to', side_effect=lambda x, y: events.append((x, y))),
            patch.object(wi, 'emit', side_effect=lambda *packets: events.extend(item.payload.mouse.flags for item in packets)),
            patch.object(wi.time, 'sleep', side_effect=events.append),
        ):
            wi.click(window, None, 200, 350)
        # Move first, give the stream time to see it, then press and release.
        self.assertEqual(events, [(200, 350), .025, 2, .025, 4, .025])

    def test_pointer_moves_with_real_absolute_input_then_pins_exact_pixel(self):
        from detection import windows_input as wi
        metrics = {76: -1920, 77: 0, 78: 3840, 79: 1080}
        with (
            patch.object(wi, 'system_metric', side_effect=metrics.get),
            patch.object(wi, 'emit') as emit,
            patch.object(wi, 'cursor_position', return_value=(201, 350)),
            patch.object(wi, 'move_cursor') as warp,
        ):
            wi.pointer_to(200, 350)
        mouse = emit.call_args.args[0].payload.mouse
        self.assertEqual(mouse.flags, 0xC001)
        # Windows maps back with left + n * width // 65536, which must give the target.
        self.assertEqual(-1920 + mouse.x * 3840 // 65536, 200)
        self.assertEqual(mouse.y * 1080 // 65536, 350)
        warp.assert_called_once_with(200, 350)

    def test_playback_waits_for_focus_to_settle_before_the_first_step(self):
        import detection
        from macro_engine import MacroRunner
        import windows_input as wi
        library = Mock()
        library.resolved_profile.return_value = SimpleNamespace(user='', credential_key='')
        runner = MacroRunner(library, lambda: 'window')
        macro = dict(kind='normal', steps=['enter'], source_profile='', repeat=1, step_delay=0, repeat_delay=0)
        order = []
        with (
            patch('macro_engine.validate'),
            patch.object(runner, 'wait', side_effect=lambda ms: order.append(('wait', ms))),
            patch.object(runner, 'keys', side_effect=lambda codes: order.append('key')),
        ):
            runner.execute(macro, [], {})
        self.assertEqual(order[:2], [('wait', wi.FOCUS_SETTLE_MS), 'key'])

    def test_credentials_round_trip_without_plaintext_files(self):
        import detection
        from ctypes import wintypes as w
        from windows_input import advapi, api, get_secret, store_secret, target_name
        key = 'temporary-test-' + uuid.uuid4().hex
        try:
            store_secret(key, 'fixture only — 한글')
            self.assertEqual(get_secret(key), 'fixture only — 한글')
        finally:
            api(advapi, 'CredDeleteW', w.BOOL, w.LPCWSTR, w.DWORD, w.DWORD)(target_name(key), 1, 0)

    def test_file_lock_excludes_a_second_instance(self):
        from windows_host import file_lock
        with TemporaryDirectory() as directory:
            lock = Path(directory) / 'resident.lock'
            with file_lock(lock):
                with self.assertRaises(BlockingIOError), file_lock(lock):
                    self.fail('Duplicate daemon acquired a locked file')
            with file_lock(lock):
                pass

    def test_gfn_profile_produces_only_explicit_split_routes(self):
        import windows_vpn as vpn
        key = base64.b64encode(bytes(range(32))).decode()
        with TemporaryDirectory() as directory:
            base = Path(directory) / 'original.conf'
            derived = Path(directory) / 'derived.conf'
            base.write_text(f'[Interface]\nPrivateKey={key}\nAddress=10.5.0.2/32\nDNS=10.5.0.1\n'
                            f'[Peer]\nPublicKey={key}\nEndpoint=8.8.4.4:51820\nAllowedIPs=0.0.0.0/0\n',
                            encoding='utf-8')
            config = vpn.read_profile(base)
            with patch('windows_vpn.read_profile', return_value=config):
                vpn.tunnel_config(derived, ['66.22.144.0/24', '66.22.131.132/32'])
            generated = derived.read_text(encoding='utf-8')
            self.assertNotIn('DNS', generated)
            self.assertNotIn('0.0.0.0/0', generated)
            self.assertIn('AllowedIPs = 66.22.144.0/24, 66.22.131.132/32', generated)

    def test_restart_leaves_the_current_window_open_when_vpn_fails(self):
        import windows_tools as tools
        with TemporaryDirectory() as directory:
            with (
                patch.object(tools, 'RUNTIME', Path(directory)),
                patch.object(tools, 'GFN_EXE', SimpleNamespace(is_file=lambda: True)),
                patch.object(tools, 'macro_input_active', return_value=False),
                patch('tool_status.vpn_lock', side_effect=nullcontext),
                patch('windows_vpn.set_connected', side_effect=ValueError('VPN failed')),
                patch('windows_tools.all_windows') as windows,
                patch('windows_tools.subprocess.Popen') as launch,
            ):
                with self.assertRaisesRegex(ValueError, 'VPN failed'):
                    tools.restart_gfn()
                windows.assert_not_called()
                launch.assert_not_called()

    def test_anti_afk_sends_relative_mouse_input_and_undoes_it(self):
        import windows_tools as tools
        login = tools.login
        game = login.Window('game', 'Demo', 'geforcenow', 100, 100, 1920, 1080)
        timers = []
        picker = SimpleNamespace(busy=False, recorder=None, pending_record=None,
                                 visual=SimpleNamespace(active=False),
                                 GLib=SimpleNamespace(timeout_add=lambda _ms, fn: timers.append(fn)))
        with (
            patch.object(tools, '_afk_due', 0),
            patch.object(tools, 'macro_input_active', return_value=False),
            patch.object(tools, 'input_idle_ms', return_value=60000),
            patch.object(login, 'is_gfn_session', return_value=True),
            patch.object(tools, 'active_window', return_value=game),
            patch.object(tools, 'cursor_position', return_value=(960, 540)),
            patch.object(tools, 'nudge_mouse') as nudge,
        ):
            tools.maybe_afk(picker, 5)
            self.assertEqual(tools._afk_due, 5 + tools.AFK_INTERVAL)
            nudge.assert_called_once_with(8, 0)
            self.assertFalse(timers.pop()())
            self.assertEqual(nudge.call_args.args, (-8, 0))

    def test_anti_afk_keeps_running_while_gfn_is_minimized(self):
        import windows_tools as tools
        picker = SimpleNamespace(busy=False, recorder=None, pending_record=None,
                                 visual=SimpleNamespace(active=False))
        other = tools.login.Window('other', 'Other', '', 0, 0, 800, 600)
        game = tools.login.Window('1a2b.77', 'Demo', 'geforcenow', 0, 0, 0, 0)
        with (
            patch.object(tools, '_afk_due', 0),
            patch.object(tools, 'macro_input_active', return_value=False),
            patch.object(tools, 'input_idle_ms', return_value=60000),
            patch.object(tools, 'active_window', return_value=other),
            patch.object(tools, 'all_windows', return_value=[game]) as windows,
            patch.object(tools, '_brief_nudge') as brief,
        ):
            tools.maybe_afk(picker, 5)
            windows.assert_called_once_with(include_minimized=True)
            self.assertTrue(tools.afk_active())
            brief.assert_called_once_with(picker, game, switch=True)
            self.assertEqual(tools._afk_due, 5 + tools.AFK_INTERVAL)

    def test_relative_mouse_packet_carries_motion(self):
        from windows_input import nudge_mouse
        with patch('windows_input.emit') as emit:
            nudge_mouse(8, -3)
        mouse = emit.call_args.args[0].payload.mouse
        self.assertEqual((mouse.x, mouse.y, mouse.flags), (8, -3, 0x1))

    def test_broker_comparison_forwards_progress_and_saves_report(self):
        import detection
        import windows_vpn_broker as broker
        events = [{'type': 'progress', 'values': ['test', i, 4, 'test', []]} for i in range(1, 5)]
        report = {'results': [1, 2, 3, 4]}
        events.append({'type': 'done', 'report': report})
        stream = io.BytesIO(''.join(json.dumps(event) + '\n' for event in events).encode())
        seen = []
        with (
            patch.object(broker, 'connection', return_value=nullcontext(stream)) as connect,
            patch('macro_library.MacroLibrary.atomic_write') as save,
        ):
            self.assertEqual(broker.scan(lambda *row: seen.append(row[1]), threading.Event()), report)
        connect.assert_called_once_with(b'b')
        self.assertEqual(seen, [1, 2, 3, 4])
        self.assertEqual(save.call_args.args[1], report)

    def test_broker_cancellation_is_not_saved(self):
        import detection
        import windows_vpn_broker as broker
        from vpn_servers import SearchCancelled
        stream = io.BytesIO(b'{"type":"cancelled"}\n')
        with (
            patch.object(broker, 'connection', return_value=nullcontext(stream)),
            patch('macro_library.MacroLibrary.atomic_write') as save,
        ):
            with self.assertRaises(SearchCancelled):
                broker.scan(lambda *_: None, threading.Event())
        save.assert_not_called()

    def test_wireguard_commands_are_rejected_in_the_app(self):
        import windows_vpn as vpn
        with (
            patch.object(vpn, 'WIREGUARD', Path(sys.executable)),
            patch.object(vpn.subprocess, 'run') as command,
        ):
            with self.assertRaisesRegex(ValueError, 'VPN service is required'):
                vpn.wireguard('/installtunnelservice', vpn.PROBE)
        command.assert_not_called()

    def test_unavailable_broker_does_not_fall_back_to_admin(self):
        import windows_vpn as vpn
        with patch('windows_vpn_broker.command', side_effect=ValueError('service unavailable')) as command:
            with self.assertRaisesRegex(ValueError, 'service unavailable'):
                vpn.set_connected(True)
        command.assert_called_once_with(b'1')
