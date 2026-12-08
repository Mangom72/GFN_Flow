"""Anti-AFK HUD: shows that anti-AFK is on and when it nudges next.

Unlike the recording HUD it takes clicks: a click folds it to its icon and back, and the
choice is remembered. It never takes keyboard focus, so a click leaves the game focused.
"""
from ui_recording import RecordingWidget, elapsed_text


class AfkWidget(RecordingWidget):
    def __init__(self, picker):
        self.running = self.next_in = 0
        self.mode = 'focused'
        self.compact = bool(picker.preferences.data.get('afk_compact', False))
        super().__init__(picker, title='Anti-AFK', namespace='gfn-anti-afk',
                         icon='input-mouse-symbolic')
        from gi.repository import Gdk
        Gtk = picker.Gtk
        # Anti-AFK has no stop hotkey; it is turned off from the F9 menu.
        self.count.get_parent().remove(self.shortcut)
        self.count.set_width_chars(0)
        self.latest.set_width_chars(22)
        self.latest.set_max_width_chars(36)
        # An event box receives the clicks the passive recording HUD lets through.
        self.window.remove(self.surface)
        self.clickable = Gtk.EventBox()
        self.clickable.set_visible_window(False)
        self.clickable.add_events(Gdk.EventMask.BUTTON_PRESS_MASK | Gdk.EventMask.BUTTON_RELEASE_MASK)
        self.clickable.add(self.surface)
        self.clickable.connect('button-release-event', self.clicked)
        self.clickable.connect('realize', self.pointer_cursor)
        self.window.add(self.clickable)
        self.apply_size()

    def make_passive(self, window):
        pass  # Stays clickable; see the module docstring.

    def pointer_cursor(self, widget):
        from gi.repository import Gdk
        surface = widget.get_window()
        if surface is not None:
            surface.set_cursor(Gdk.Cursor.new_from_name(widget.get_display(), 'pointer'))

    def clicked(self, _widget, event):
        if event.button != 1:
            return False
        self.toggle_compact()
        return True

    def toggle_compact(self):
        self.compact = not self.compact
        try:
            self.picker.preferences.set('afk_compact', self.compact)
        except (OSError, ValueError):
            pass  # Still folds for this session.
        self.apply_size()
        self.render()

    def apply_size(self):
        for label in (self.clock, self.count, self.latest):
            label.set_visible(not self.compact)
        self.indicator.set_pixel_size(16 if self.compact else 12)
        self.window.set_size_request(-1 if self.compact else 220, -1)
        style = self.surface.get_style_context()
        (style.add_class if self.compact else style.remove_class)('afk-compact')
        self.window.resize(1, 1)  # Shrink to the new natural size; GTK windows keep their old size.

    def show(self, game):
        super().show(game)
        self.apply_size()  # show_all would reveal the folded labels again.

    def set_state(self, game, running, next_in, mode):
        """mode: 'focused', 'background' (brief focus switch), 'desktop' (brief switch to GFN's
        virtual desktop), 'paused' (waits for GFN focus) or 'elsewhere' (GFN is on another desktop
        and the user turned desktop switching off)."""
        self.running, self.next_in = max(0, int(running)), max(0, int(next_in))
        self.mode = mode
        if self.window.get_visible():
            self.render()
        else:
            self.show(game)

    def update(self, *_):
        self.render()

    def render(self):
        tr = self.picker.tr
        self.clock.set_text(elapsed_text(self.running))
        self.count.set_text(tr('Anti-AFK on'))
        if self.mode == 'paused':
            detail = tr('Paused · focus GFN')
        elif self.mode == 'elsewhere':
            detail = tr('Paused · GFN is on another desktop')
        else:
            source = {'background': 'Next input in {time} · background',
                      'desktop': 'Next input in {time} · other desktop'}.get(self.mode, 'Next input in {time}')
            detail = tr(source).format(time=elapsed_text(self.next_in))
        self.latest.set_text(detail)
        hint = tr('Click to show details.') if self.compact else tr('Click to show only the icon.')
        description = ' '.join((tr('Anti-AFK has been on for {elapsed}. Turn it off from the F9 menu.').format(
            elapsed=elapsed_text(self.running)), detail, hint))
        self.window.get_accessible().set_description(description)
        self.window.set_tooltip_text(description)
