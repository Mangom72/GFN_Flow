"""Render GTK UI states using temporary synthetic macros, without desktop input."""
import argparse
from pathlib import Path
import tempfile
import time
import gc

from auto_macro import Picker
from detection import login
from macro_library import MacroLibrary, new_macro
from macro_manager import Manager
from ui_theme import STATUS_CSS
from ui_recording import RecordingWidget
from ui_playback import PlaybackWidget
from macro_recorder import recorded_action_hint

ROOT = Path(__file__).resolve().parent


def capture(window, GLib, path):
    loop = GLib.MainLoop()
    def save():
        pixbuf = window.get_pixbuf()
        pixbuf.savev(str(path), 'png', [], [])
        loop.quit()
        return False
    GLib.timeout_add(80, save)
    loop.run()


def fixture(path):
    library = MacroLibrary(path, [
        login.Profile('스타레일', 'Star Rail', 'demo@example.invalid', 'demo-key', 1920, 1080, ['id', 'tab', 'pw', 'enter']),
        login.Profile('젠존제', 'Zenless', 'demo@example.invalid', 'demo-key', 1920, 1080, ['id', 'tab', 'pw', 'enter']),
        login.Profile('명조', 'Wuthering', 'demo@example.invalid', 'demo-key', 1920, 1080, ['click:960,500', 'id', 'tab', 'pw', 'enter']),
        login.Profile('이환', 'Neverness', 'demo@example.invalid', 'demo-key', 1920, 1080, ['id', 'tab', 'pw', 'enter']),
    ])
    macro = new_macro('normal')
    macro.update(name='Confirm menu', game='스타레일', title_re='Star Rail', steps=['key:Enter'])
    library.put(macro)
    return library


def vpn_fixture(direct_fastest=False):
    rows = [dict(hostname='jp1001.nordvpn.com', address='93.118.43.12', city='Osaka',
                 samples=8, failures=0, latency=32.4, variation=1.2),
            dict(hostname='jp1000.nordvpn.com', address='93.118.43.11', city='Tokyo',
                 samples=8, failures=0, latency=40.6, variation=3.8),
            dict(hostname='jp756.nordvpn.com', address='93.118.43.10', city='Current',
                 samples=8, failures=1, latency=47.1, variation=5.2)]
    direct = dict(kind='direct', hostname='Without VPN', city='Direct', samples=8, failures=0,
                  latency=18.5 if direct_fastest else 65.2, variation=.8,
                  interface='eth0', dev='eth0', gateway='192.0.2.1', prefsrc='192.0.2.2')
    for row in rows:
        row['kind'] = 'vpn'
    return dict(version=2, backend='split', method='tcp-connect', target='66.22.144.44:443', direct=direct,
                best=rows[0], results=([direct] + rows if direct_fastest else rows + [direct]), tested_at=1792074000)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--output', type=Path, default=ROOT / 'ui-previews')
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    count = 0
    with tempfile.TemporaryDirectory() as directory:
        for width in (360, 430, 920):
            library = fixture(Path(directory) / f'library-{width}.json')
            picker = Picker(preview=True, width=width, library=library)
            picker.legacy_profiles = library.source_profiles
            picker.scan = lambda: None
            manager = Manager(picker, offscreen=True, width=width, height=600)
            manager.show()
            picker.render()
            picker.show_settings()
            capture(picker.window, picker.GLib, args.output / f'settings-en-{width}.png')
            picker.settings_page.language.set_active_id('ko')
            capture(picker.window, picker.GLib, args.output / f'settings-ko-{width}.png')
            capture(manager.window, picker.GLib, args.output / f'library-ko-{width}.png')
            manager.edit(library.macros[0])
            manager.editor.get_children()[0].set_current_page(0)
            capture(manager.window, picker.GLib, args.output / f'editor-ko-{width}.png')
            picker.settings_page.language.set_active_id('en')
            gc.collect()
            capture(picker.window, picker.GLib, args.output / f'settings-en-restored-{width}.png')
            def vpn_snapshot(name):
                while picker.Gtk.events_pending():
                    picker.Gtk.main_iteration_do(False)
                adjustment = picker.settings_page.scroll.get_vadjustment()
                adjustment.set_value(max(0, picker.settings_page.vpn.root.get_allocation().y - 12))
                capture(picker.window, picker.GLib, args.output / f'vpn-{name}-{width}.png')
            vpn_snapshot('ready')
            picker.game = (login.Window('vpn-game', 'GeForce NOW Demo', 'GeForceNOW', 0, 0, 1920, 1080), None)
            picker.refresh_vpn_search()
            vpn_snapshot('in-game-en')
            picker.settings_page.language.set_active_id('ko')
            vpn_snapshot('in-game-ko')
            picker.game = None
            picker.settings_page.language.set_active_id('en')
            picker.vpn_testing = True
            picker.vpn_test_state = dict(stage='test', index=3, total=5, server='jp1001.nordvpn.com', rows=vpn_fixture()['results'][:2])
            picker.refresh_vpn_search()
            vpn_snapshot('running')
            picker.vpn_testing = False
            picker.vpn_test_state = {}
            picker.vpn_report = vpn_fixture()
            picker.settings_page.language.set_active_id('ko')
            vpn_snapshot('results-ko')
            picker.settings_page.language.set_active_id('en')
            vpn_snapshot('results-en')
            picker.vpn_report = vpn_fixture(True)
            picker.refresh_vpn_search()
            vpn_snapshot('direct-fastest')
            picker.vpn_report = {}
            picker.refresh_vpn_search()
            count += 7
            picker.leave_settings()
            manager.show_library()
            count += 5
            remembered = login.Window('remembered', 'GeForce NOW Super Raft Boat Classic', 'GeForceNOW', 0, 0, 1920, 1080)
            library.remember_detected([(remembered, None)])
            picker.game = (remembered, None)
            picker.render()
            capture(picker.window, picker.GLib, args.output / f'remembered-game-picker-{width}.png')
            manager.edit(new_macro('normal'))
            manager.editor.get_children()[0].set_current_page(0)
            identity = next(key for key, pair in manager.target.options.items() if pair[0] == 'Salsa Now')
            manager.target.choice.set_active_id(identity)
            capture(manager.window, picker.GLib, args.output / f'remembered-game-editor-{width}.png')
            count += 2
            picker.game = None
            manager.show_library()
            picker.render()
            for state, status in [('off', dict(vpn=False, afk=False)),
                                  ('on', dict(vpn=True, afk=True)),
                                  ('unknown', dict(vpn=None, afk=None))]:
                picker.apply_tool_status(status)
                capture(picker.window, picker.GLib, args.output / f'tools-{state}-{width}.png')
                count += 1
            for language in ('en', 'ko'):
                picker.localizer.set_language(language)
                picker.request_gfn_restart()
                capture(picker.window, picker.GLib, args.output / f'gfn-restart-{language}-{width}.png')
                picker.dismiss_restart_confirmation()
                count += 1
            picker.localizer.set_language('en')
            def snapshot(name):
                nonlocal count
                capture(manager.window, picker.GLib, args.output / f'{name}-{width}.png')
                count += 1
            snapshot('library')
            library.macros[-1]['hidden'] = True
            manager.refresh()
            snapshot('empty-category')
            library.macros[-1]['hidden'] = False
            manager.refresh()
            group_path = picker.Gtk.TreePath.new_from_string('0')
            manager.tree.collapse_row(group_path)
            snapshot('library-collapsed')
            manager.tree.expand_row(group_path, False)
            manager.tree.get_selection().select_path('0:0')
            manager.tree.grab_focus()
            manager.hovered = library.macros[1]['id']
            manager.tree.queue_draw()
            snapshot('selected-hover')
            manager.edit(library.macros[0])
            snapshot('editor-actions')
            sections = manager.editor.get_children()[0]
            sections.set_current_page(0)
            snapshot('editor-settings')
            settings_scroll = sections.get_nth_page(0)
            adjustment = settings_scroll.get_vadjustment()
            adjustment.set_value(max(0, manager.credentials.get_allocation().y - 20))
            snapshot('editor-account')
            manager.edit(library.macros[-1])
            manager.editor.get_children()[0].set_current_page(0)
            snapshot('editor-normal')
            sections = manager.editor.get_children()[0]
            sections.set_current_page(1)
            manager.steps_view.get_selection().select_path(0)
            manager.inputs.key.set_active_id('A')
            manager.inputs.modifiers['Ctrl'].set_active(True)
            snapshot('input-key')
            manager.record_setup()
            snapshot('record-setup')
            manager.arm_recording()
            manager.show(refresh=False)
            snapshot('record-armed')
            manager.record_back()
            for recorded in ('down:W', 'button:Right,1', 'wheel:0,-1', 'move:960,540'):
                manager.inputs.load(recorded)
                snapshot('record-' + recorded.split(':')[0])
            manager.record_request = dict(replace=True)
            manager.accept_recording(['move:960,540', 'button:Left,1', 'wait:200', 'button:Left,0',
                                      'down:W', 'wait:500', 'up:W'], 'Recording stopped.')
            snapshot('record-review')
            manager.discard_recording()
            snapshot('record-discard')
            manager.say('')
            manager.inputs.action.set_active_id('click')
            manager.inputs.x.set_value(960)
            manager.inputs.y.set_value(540)
            snapshot('input-click')
            manager.inputs.action.set_active_id('text')
            manager.inputs.text.get_buffer().set_text('Hello, GFN!\nSecond line of text.')
            snapshot('input-text')
            manager.inputs.action.set_active_id('key')
            manager.inputs.key.get_child().set_text('Unknown key')
            snapshot('input-invalid')
            manager.new_action()
            sections.set_current_page(0)
            manager.target.choice.set_active_id('custom')
            manager.target.match.set_active_id('contains')
            manager.target.game.set_text('Custom game')
            manager.target.contains.set_text('Demo [EU] (DX12)')
            adjustment = sections.get_nth_page(0).get_vadjustment()
            adjustment.set_value(max(0, manager.target.root.get_allocation().y - 20))
            snapshot('input-custom-game')
            library.history = [dict(name='스타레일 login', status='Completed', duration=3.1, at=time.time(), id='demo', completed=4),
                               dict(name='Long menu macro name for checking overflow', status='Cancelled', duration=1.2, at=time.time(), id='demo', completed=2)]
            manager.refresh_history()
            manager.show_history()
            snapshot('history')
            manager.choose_file(True)
            snapshot('files')
            manager.show_library()
            manager.search.set_text('no results')
            manager.search.emit('search-changed')
            snapshot('empty-search')
            manager.search.set_text('')
            manager.search.emit('search-changed')
            manager.library.macros[0]['game'] = 'A very long <game> name & details to check truncation at small widths'
            manager.refresh()
            snapshot('long-name')
            if width == 360:
                picker.message = 'Focus the matching game to run its macros.'
                picker.game = (login.Window('demo', 'Star Rail', 'GeForceNOW', 0, 0, 1920, 1080), library.source_profiles[0])
                picker.render()
                capture(picker.window, picker.GLib, args.output / 'game-picker-360.png')
                count += 1
                picker.quick_sections['login'].set_expanded(False)
                capture(picker.window, picker.GLib, args.output / 'game-picker-collapsed-360.png')
                count += 1
            manager.window.destroy()
            picker.window.destroy()
        for width, height in ((360, 420), (430, 520), (920, 640)):
            library = fixture(Path(directory) / f'dense-{width}.json')
            for index in range(30):
                macro = new_macro('login' if index < 15 else 'normal')
                macro.update(name=f'Menu action {index + 1}', game='스타레일', title_re='Star Rail', steps=['key:Enter'])
                library.macros.append(macro)
            picker = Picker(preview=True, width=width, height=height, library=library)
            manager = Manager(picker, offscreen=True, width=width, height=height)
            manager.show()
            picker.render()
            for name, window, scroll in (('library', manager.window, manager.library_scroll),
                                         ('picker', picker.window, picker.quick_scroll)):
                capture(window, picker.GLib, args.output / f'dense-{name}-{width}x{height}.png')
                adjustment = scroll.get_vadjustment()
                adjustment.set_value(adjustment.get_upper() - adjustment.get_page_size())
                capture(window, picker.GLib, args.output / f'dense-{name}-bottom-{width}x{height}.png')
                count += 2
            picker.request_gfn_restart()
            capture(picker.window, picker.GLib, args.output / f'gfn-restart-en-{width}x{height}.png')
            picker.dismiss_restart_confirmation()
            count += 1
            if width == 360:
                picker.show_settings()
                capture(picker.window, picker.GLib, args.output / f'settings-en-{width}x{height}.png')
                picker.settings_page.language.set_active_id('ko')
                capture(picker.window, picker.GLib, args.output / f'settings-ko-{width}x{height}.png')
                picker.settings_page.language.set_active_id('en')
                picker.vpn_report = vpn_fixture(True)
                picker.refresh_vpn_search()
                while picker.Gtk.events_pending():
                    picker.Gtk.main_iteration_do(False)
                adjustment = picker.settings_page.scroll.get_vadjustment()
                adjustment.set_value(picker.settings_page.vpn.root.get_allocation().y - 12)
                capture(picker.window, picker.GLib, args.output / f'vpn-direct-fastest-{width}x{height}.png')
                picker.vpn_report = {}
                picker.refresh_vpn_search()
                picker.leave_settings()
                count += 3
                manager.edit(library.macros[-1])
                manager.record_setup()
                capture(manager.window, picker.GLib, args.output / f'record-setup-{width}x{height}.png')
                count += 1
                manager.arm_recording()
                manager.show(refresh=False)
                capture(manager.window, picker.GLib, args.output / f'record-armed-{width}x{height}.png')
                count += 1
                manager.record_back()
                manager.record_request = dict(replace=True)
                manager.accept_recording(['down:W', 'wait:500', 'up:W'], 'Recording stopped.')
                capture(manager.window, picker.GLib, args.output / f'record-review-{width}x{height}.png')
                count += 1
                manager.discard_recording()
                manager.say('')
                manager.steps_view.get_selection().select_path(0)
                for action in ('wait', 'click', 'key', 'text', 'invalid'):
                    manager.inputs.action.set_active_id('key' if action == 'invalid' else action)
                    if action == 'key':
                        manager.inputs.key.set_active_id('ENTER')
                    elif action == 'text':
                        manager.inputs.text.get_buffer().set_text('Two lines\nof text')
                    elif action == 'invalid':
                        manager.inputs.key.get_child().set_text('Unknown key')
                    capture(manager.window, picker.GLib, args.output / f'input-{action}-{width}x{height}.png')
                    count += 1
            manager.window.destroy()
            picker.window.destroy()
        hud_picker = Picker(preview=True, library=fixture(Path(directory) / 'hud.json'))
        hud = RecordingWidget(hud_picker)
        hud.show(login.Window('demo', 'Demo', 'GeForceNOW', 0, 0, 1280, 720))
        for language in ('en', 'ko'):
            hud_picker.localizer.set_language(language)
            for name, actions, elapsed, step in (
                    ('start', 0, 0, None), ('active', 23, 75, 'button:Left,1'),
                    ('limit', 1000, 300, 'move:10000,10000'), ('key', 5, 2, 'up:BACKSPACE'),
                    ('scroll', 9, 3, 'wheel:-120,120'), ('masked', 11, 4, 'down:A')):
                hud.last_action = None
                hud.update(actions, elapsed, recorded_action_hint(step) if step else None)
                capture(hud.window, hud_picker.GLib, args.output / f'recording-hud-{language}-{name}.png')
                count += 1
        hud.hide()
        playback = PlaybackWidget(hud_picker)
        for language in ('en', 'ko'):
            hud_picker.localizer.set_language(language)
            for name, step, total, repeat, repeats, action, elapsed in (
                    ('start', 0, 13, 1, 1, None, 0),
                    ('wait', 3, 13, 1, 1, 'wait', 75),
                    ('repeat', 4, 8, 3, 5, 'key', 92),
                    ('credentials', 7, 13, 1, 1, 'pw', 12),
                    ('long', 1000, 1000, 100, 100, 'text', 300)):
                playback.show(login.Window('demo', 'Demo', 'GeForceNOW', 0, 0, 1280, 720),
                              'Long macro name ' * 7 if name == 'long' else 'Daily quest', total)
                playback.stop_timer()
                if action:
                    playback.set_progress(step, total, repeat, repeats, action)
                playback.update(step, elapsed)
                capture(playback.window, hud_picker.GLib, args.output / f'playback-hud-{language}-{name}.png')
                playback.hide()
                count += 1
            for outcome in ('completed', 'cancelled', 'failed'):
                playback.show(login.Window('demo', 'Demo', 'GeForceNOW', 0, 0, 1280, 720),
                              'Daily quest', 12, 5)
                playback.set_progress(3, 12, 2, 5, 'wait')
                playback.finish(outcome, completed=14)
                playback.stop_timer()
                capture(playback.window, hud_picker.GLib, args.output / f'playback-hud-{language}-{outcome}.png')
                playback.hide()
                count += 1
        hud_picker.window.destroy()
        # The existing GFN status widgets use this CSS; preview its actual GTK
        # controls offscreen without starting network polling or a layer window.
        Gtk, GLib = picker.Gtk, picker.GLib
        status = Gtk.OffscreenWindow()
        provider = Gtk.CssProvider()
        provider.load_from_data(STATUS_CSS)
        Gtk.StyleContext.add_provider_for_screen(status.get_screen(), provider, 601)
        row = Gtk.Box(spacing=8)
        row.set_border_width(12)
        for title, tone in [('VPN', 'buff-ok'), ('Login', 'buff-idle'), ('Error', 'buff-error')]:
            button = Gtk.Button(label=title)
            button.get_style_context().add_class('buff')
            button.get_style_context().add_class(tone)
            row.pack_start(button, False, False, 0)
        status.add(row)
        status.show_all()
        capture(status, GLib, args.output / 'status-controls.png')
        status.destroy()
        count += 1
    print(f'Rendered {count} GTK previews in {args.output}')


if __name__ == '__main__':
    main()
