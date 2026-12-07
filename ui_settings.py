"""Settings stay inside the same popup and preserve the page beneath them."""
import sys

from preferences import DEFAULT_SHORTCUTS, F9_SCOPES, shortcut_error, shortcut_label


SHORTCUT_TITLES = dict(picker='Open / stop macros', vpn='VPN on / off', hotspot='Toggle hotspot')


class ShortcutSettings:
    def __init__(self, picker):
        self.picker = picker
        self.target = None
        self.status = ''
        Gtk = picker.Gtk
        self.root = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        self.root.get_style_context().add_class('context-bar')
        self.root.set_margin_top(12)
        self.root.pack_start(picker.label('Shortcuts', 'section'), False, False, 0)
        self.buttons = {}
        self.windows = sys.platform == 'win32'
        for action, title in SHORTCUT_TITLES.items():
            row = Gtk.Box(spacing=12)
            row.pack_start(picker.label(title), True, True, 0)
            if self.windows:
                button = Gtk.Button()
                button.set_size_request(90, -1)
                button.connect('clicked', lambda _, action=action: self.begin(action))
                row.pack_end(button, False, False, 0)
                self.buttons[action] = button
            else:
                row.pack_end(picker.label(DEFAULT_SHORTCUTS[action], 'shortcut-key'), False, False, 0)
            self.root.pack_start(row, False, False, 0)
        if self.windows:
            self.root.pack_start(picker.label('Select a shortcut, then press the new key.', 'muted'), False, False, 0)
            self.notice = picker.label('', 'muted', localize=False)
            self.notice.set_no_show_all(True)
            self.root.pack_start(self.notice, False, False, 0)
            reset = picker.button('Restore default shortcuts', lambda: self.save(DEFAULT_SHORTCUTS))
            reset.set_halign(Gtk.Align.END)
            self.root.pack_start(reset, False, False, 0)
            picker.localizer.bind(self.root, 'render', lambda _: self.refresh())
            picker.stack.connect('notify::visible-child-name', self.page_changed)

    def page_changed(self, stack, *_):
        if stack.get_visible_child_name() != 'settings':
            self.cancel()

    def refresh(self):
        hotkeys = getattr(self.picker, 'hotkeys', None)
        for action, button in self.buttons.items():
            current = self.picker.shortcut_name(action)
            button.set_label(self.picker.tr('Press a key…') if action == self.target else current)
            button.get_accessible().set_name(f'{self.picker.tr(SHORTCUT_TITLES[action])}: {button.get_label()}')
        status = self.status or ('Saved shortcuts were unavailable at startup. Check the current shortcuts.'
                                 if hotkeys and hotkeys.startup_warning else '')
        self.notice.set_text(self.picker.tr(status))
        self.notice.set_visible(bool(status))

    def begin(self, action):
        if self.target == action:
            self.cancel()
            return
        self.target = action
        self.status = 'Use F1–F12 with optional Ctrl, Alt or Shift. Esc cancels.'
        hotkeys = getattr(self.picker, 'hotkeys', None)
        if hotkeys:
            hotkeys.capturing = True
        self.refresh()

    def cancel(self):
        if not self.target:
            return
        self.target, self.status = None, ''
        hotkeys = getattr(self.picker, 'hotkeys', None)
        if hotkeys:
            hotkeys.capturing = False
        self.refresh()

    def key(self, event):
        if not self.target:
            return False
        from gi.repository import Gdk
        if event.keyval == Gdk.KEY_Escape:
            self.cancel()
            return True
        if event.keyval in (Gdk.KEY_Control_L, Gdk.KEY_Control_R, Gdk.KEY_Alt_L,
                           Gdk.KEY_Alt_R, Gdk.KEY_Shift_L, Gdk.KEY_Shift_R):
            return True
        masks = Gdk.ModifierType
        if (Gdk.KEY_F1 <= event.keyval <= Gdk.KEY_F12
                and not event.state & (masks.SUPER_MASK | masks.META_MASK | masks.MOD4_MASK)):
            modifiers = sum(flag for mask, flag in ((masks.MOD1_MASK, 1), (masks.CONTROL_MASK, 2),
                                                    (masks.SHIFT_MASK, 4)) if event.state & mask)
            self.capture_chord((modifiers, event.keyval - Gdk.KEY_F1 + 0x70))
        else:
            self.status = 'Use F1–F12 with optional Ctrl, Alt or Shift. Esc cancels.'
            self.refresh()
        return True

    def capture_chord(self, chord):
        if not self.target:
            return
        modifiers, key = chord
        candidate = shortcut_label(chord) if modifiers <= 7 and 0x70 <= key <= 0x7b else ''
        self.status = shortcut_error(self.target, candidate) or ''
        if self.status:
            self.refresh()
            return
        shortcuts = {action: self.picker.shortcut_name(action) for action in SHORTCUT_TITLES}
        if any(candidate == label for action, label in shortcuts.items() if action != self.target):
            self.status = 'Choose a different shortcut for each action.'
            self.refresh()
            return
        shortcuts[self.target] = candidate
        self.save(shortcuts)

    def save(self, shortcuts):
        try:
            self.picker.change_shortcuts(shortcuts)
        except OSError:
            self.status = 'Unable to save settings.'
        except ValueError as error:
            self.status = str(error)
        else:
            self.cancel()
            self.status = ''
        self.refresh()


class SettingsPage:
    def __init__(self, picker):
        self.picker = picker
        self.updating = False
        Gtk = picker.Gtk
        self.root = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        self.root.get_style_context().add_class('panel')
        header = Gtk.Box(spacing=8)
        header.pack_start(picker.button('Back', picker.leave_settings), False, False, 0)
        header.pack_start(picker.label('Settings', 'heading'), True, True, 0)
        header.pack_end(picker.button('Close', picker.close), False, False, 0)
        self.root.pack_start(header, False, False, 0)
        scroll = Gtk.ScrolledWindow()
        self.scroll = scroll
        scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        content = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        if picker.width >= 640:
            content.set_halign(Gtk.Align.START)
            content.set_size_request(560, -1)
        scroll.add(content)
        self.root.pack_start(scroll, True, True, 0)
        content.pack_start(picker.label('Appearance', 'section'), False, False, 0)

        def row(title, control, vertical=False):
            orientation = Gtk.Orientation.VERTICAL if vertical else Gtk.Orientation.HORIZONTAL
            box = Gtk.Box(orientation=orientation, spacing=4 if vertical else 12)
            name = picker.label(title)
            name.set_mnemonic_widget(control)
            box.pack_start(name, True, True, 0)
            control.set_valign(Gtk.Align.CENTER)
            control.get_accessible().set_name(title)
            box.pack_end(control, False, False, 0)
            content.pack_start(box, False, False, 0)

        self.language = Gtk.ComboBoxText()
        for identity, title in [('en', 'English'), ('ko', '한국어')]:
            self.language.append(identity, title)
        self.language.set_active_id(picker.preferences.data['language'])
        row('Language', self.language)
        self.animations = Gtk.Switch()
        self.animations.set_active(picker.preferences.data['animations'])
        row('Page animations', self.animations)
        self.size = Gtk.ComboBoxText()
        for identity, title in [('compact', 'Compact'), ('standard', 'Standard'), ('large', 'Large')]:
            self.size.append(identity, title)
        self.size.set_active_id(picker.preferences.data['size'])
        row('Widget size', self.size)

        section = picker.label('F9 behavior', 'section')
        section.get_style_context().add_class('context-bar')
        section.set_margin_top(8)
        content.pack_start(section, False, False, 0)
        self.f9_scope = Gtk.ComboBoxText()
        for identity, label in F9_SCOPES.items():
            self.f9_scope.append(identity, label)
        self.f9_scope.set_active_id(picker.preferences.data['f9_scope'])
        row('Open the picker', self.f9_scope, vertical=True)
        self.first_f9 = Gtk.Switch()
        self.first_f9.set_active(picker.preferences.data['first_f9'])
        row('Run login macro on first F9', self.first_f9)
        content.pack_start(picker.label('Login runs only while its game is focused.', 'muted'), False, False, 0)
        self.reopen_after_macro = Gtk.Switch()
        self.reopen_after_macro.set_active(picker.preferences.data['reopen_after_macro'])
        row('Reopen picker after normal macros', self.reopen_after_macro)

        self.afk_background = None
        if sys.platform == 'win32':
            section = picker.label('Anti-AFK', 'section')
            section.get_style_context().add_class('context-bar')
            section.set_margin_top(8)
            content.pack_start(section, False, False, 0)
            self.afk_background = Gtk.Switch()
            self.afk_background.set_active(picker.preferences.data['afk_background'])
            row('Keep GFN alive in the background', self.afk_background)
            hint = picker.label('Every 5 minutes, briefly switches to GeForce NOW to move the mouse, '
                                'then switches back. Off: only works while GFN is focused.', 'muted')
            hint.set_line_wrap(True)
            hint.set_xalign(0)
            content.pack_start(hint, False, False, 0)

        self.shortcuts = ShortcutSettings(picker)
        from ui_vpn import VpnPanel
        self.vpn = VpnPanel(picker)
        content.pack_start(self.vpn.root, False, False, 0)
        content.pack_start(self.shortcuts.root, False, False, 0)
        self.notice = picker.label('', 'input-error')
        self.notice.set_no_show_all(True)
        self.root.pack_end(self.notice, False, False, 0)
        saved = picker.help_button('Saved automatically', 'Saved automatically')
        saved.set_halign(Gtk.Align.END)
        self.root.pack_end(saved, False, False, 0)
        self.controls = dict(language=self.language, size=self.size, animations=self.animations,
                             f9_scope=self.f9_scope, first_f9=self.first_f9, reopen_after_macro=self.reopen_after_macro)
        if self.afk_background is not None:
            self.controls['afk_background'] = self.afk_background
        for key, control in self.controls.items():
            if isinstance(control, Gtk.Switch):
                control.connect('notify::active', lambda widget, _, key=key: self.change(key, widget.get_active()))
            else:
                control.connect('changed', lambda widget, key=key: self.change(key, widget.get_active_id()))

    def change(self, key, value):
        if self.updating:
            return
        previous = self.picker.preferences.data[key]
        try:
            self.picker.preferences.set(key, value)
        except (OSError, ValueError):
            self.notice.set_text(self.picker.tr('Unable to save settings.'))
            self.notice.show()
            control = self.controls[key]
            self.updating = True
            try:
                if isinstance(control, self.picker.Gtk.Switch):
                    control.set_active(previous)
                else:
                    control.set_active_id(previous)
            finally:
                self.updating = False
            return
        self.notice.hide()
        self.picker.apply_preferences()

