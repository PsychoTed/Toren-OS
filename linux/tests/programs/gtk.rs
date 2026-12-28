// SPDX-License-Identifier: MIT OR Apache-2.0

//! A small program with GTK 4, the usual library: a text field, a drop-down list and a button, in colours that a test
//! finds on the screen. The window turns green when `hello` is typed, and pink when the button is pressed. With `bar` it
//! has a title bar of its own, as most programs with GTK.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};

type Object = *mut c_void;

// Of the libraries `gtk-4`, `gobject-2.0` and `glib-2.0`.
unsafe extern "C" {
    fn gdk_display_get_default() -> Object;
    fn gtk_header_bar_new() -> Object;
    fn gtk_init();
    fn gtk_box_append(parent: Object, child: Object);
    fn gtk_box_new(orientation: c_int, spacing: c_int) -> Object;
    fn gtk_button_new_with_label(text: *const c_char) -> Object;
    fn gtk_css_provider_load_from_string(provider: Object, text: *const c_char);
    fn gtk_css_provider_new() -> Object;
    fn gtk_drop_down_new_from_strings(strings: *const *const c_char) -> Object;
    fn gtk_editable_get_text(editable: Object) -> *const c_char;
    fn gtk_entry_new() -> Object;
    fn gtk_style_context_add_provider_for_display(display: Object, provider: Object, priority: u32);
    fn gtk_widget_set_name(widget: Object, name: *const c_char);
    fn gtk_window_new() -> Object;
    fn gtk_window_present(window: Object);
    fn gtk_window_set_child(window: Object, child: Object);
    fn gtk_window_set_default_size(window: Object, width: c_int, height: c_int);
    fn gtk_window_set_title(window: Object, title: *const c_char);
    fn gtk_window_set_titlebar(window: Object, bar: Object);
    fn g_main_context_iteration(context: Object, may_block: c_int) -> c_int;
    fn g_signal_connect_data(
        object: Object,
        signal: *const c_char,
        handler: extern "C" fn(Object, Object),
        data: Object,
        destroy: *const c_void,
        flags: c_int,
    ) -> u64;
}

const COLOURS: &CStr = c"
    #before { background: #205070; }
    #typed { background: #207030; }
    #pressed { background: #702050; }
    headerbar { background: #3060c0; }
    entry { background: #e0d010; }
    button { background: #e08010; border: none; box-shadow: none; }
    #press { background: #c02020; }
    popover contents { background: #8040c0; }
    listview, row { background: none; }
";

static IS_OPEN: AtomicBool = AtomicBool::new(true);

extern "C" fn closed(_window: Object, _: Object) {
    IS_OPEN.store(false, Ordering::Relaxed);
}

extern "C" fn typed(entry: Object, window: Object) {
    // SAFETY: GTK calls this with the entry, whose text is there until it changes, and the window is open.
    unsafe {
        if CStr::from_ptr(gtk_editable_get_text(entry)) == c"hello" {
            gtk_widget_set_name(window, c"typed".as_ptr());
        }
    }
}

extern "C" fn pressed(_button: Object, window: Object) {
    // SAFETY: the window is open as long as its button is there.
    unsafe { gtk_widget_set_name(window, c"pressed".as_ptr()) };
}

fn main() {
    // SAFETY: all from this one thread, with objects of the right kinds, and texts that end with a zero.
    unsafe {
        gtk_init();
        let provider = gtk_css_provider_new();
        gtk_css_provider_load_from_string(provider, COLOURS.as_ptr());
        gtk_style_context_add_provider_for_display(gdk_display_get_default(), provider, 800);

        let window = gtk_window_new();
        let connect = |object, signal: &CStr, handler| {
            g_signal_connect_data(object, signal.as_ptr(), handler, window, null(), 0);
        };
        gtk_window_set_title(window, c"GTK".as_ptr());
        gtk_window_set_default_size(window, 400, 300);
        gtk_widget_set_name(window, c"before".as_ptr());
        connect(window, c"destroy", closed);
        if std::env::args().nth(1).as_deref() == Some("bar") {
            gtk_window_set_titlebar(window, gtk_header_bar_new());
        }
        let rows = gtk_box_new(1, 12);
        gtk_window_set_child(window, rows);

        let entry = gtk_entry_new();
        connect(entry, c"changed", typed);
        gtk_box_append(rows, entry);
        let texts = [c"One".as_ptr(), c"Two".as_ptr(), c"Three".as_ptr(), null()];
        gtk_box_append(rows, gtk_drop_down_new_from_strings(texts.as_ptr()));
        let button = gtk_button_new_with_label(c"Press".as_ptr());
        gtk_widget_set_name(button, c"press".as_ptr());
        connect(button, c"clicked", pressed);
        gtk_box_append(rows, button);

        gtk_window_present(window);
        while IS_OPEN.load(Ordering::Relaxed) {
            g_main_context_iteration(null_mut(), 1);
        }
    }
    println!("the end");
}
