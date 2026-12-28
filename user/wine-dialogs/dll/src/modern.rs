// SPDX-License-Identifier: MIT OR Apache-2.0
//! `IFileOpenDialog` and `IFileSaveDialog`, the dialogs since Windows Vista.
//!
//! Each object here has one of Wine's own in it, which gets all that the program sets, and answers what is not here. Only
//! `Show` is ours, and what tells its result.

use super::api::*;
use super::ask::{Picked, ask};
use super::text::{Filter, Question, file_name, offsets, with_ending};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use core::ffi::c_void;
use core::mem::transmute;
use core::ptr::null_mut;
use core::sync::atomic::{AtomicU32, Ordering};

type Object = *mut c_void;

const fn com(first: u32) -> Guid {
    Guid(first, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46])
}

const UNKNOWN: Guid = com(0);
const CLASS_FACTORY: Guid = com(1);
const MODAL_WINDOW: Guid = Guid(
    0xB4DB_1657,
    0x70D7,
    0x485E,
    [0x8E, 0x3E, 0x6F, 0xCB, 0x5A, 0x5C, 0x18, 0x02],
);
const FILE_DIALOG: Guid = Guid(
    0x42F8_5136,
    0xDB7E,
    0x439C,
    [0x85, 0xF1, 0xE4, 0x07, 0x5D, 0x13, 0x5F, 0xC8],
);
const OPEN_DIALOG: Guid = Guid(
    0xD57C_7288,
    0xD4AD,
    0x4768,
    [0xBE, 0x02, 0x9D, 0x96, 0x95, 0x32, 0xD9, 0x60],
);
const SAVE_DIALOG: Guid = Guid(
    0x84BC_CD23,
    0x5FDE,
    0x4CDB,
    [0xAE, 0xA4, 0xAF, 0x64, 0xB8, 0x3D, 0x78, 0xAB],
);
const SHELL_ITEM: Guid = Guid(
    0x4382_6D1E,
    0xE718,
    0x42EE,
    [0xBC, 0x55, 0xA1, 0xE2, 0x61, 0xC3, 0x7B, 0xFE],
);
/// The classes, as programs name them.
const OPEN_CLASS: Guid = Guid(
    0xDC1C_5A9C,
    0xE88A,
    0x4DDE,
    [0xA5, 0xA1, 0x60, 0xF8, 0x2A, 0x20, 0xAE, 0xF7],
);
const SAVE_CLASS: Guid = Guid(
    0xC0B4_E2F3,
    0xBA21,
    0x4773,
    [0x8D, 0xBA, 0x33, 0x5E, 0xC9, 0x46, 0xEB, 0x8B],
);

/// `FOS_PICKFOLDERS`.
const FOLDERS: u32 = 0x20;

/// Call the function with this number in an object's table.
///
/// # Safety
/// The object must live and have a function of this number with these arguments.
macro_rules! call {
    ($object:expr, $number:literal $(, $arg:expr => $type:ty)*) => {{
        let object: Object = $object;
        let table = *object.cast::<*const [*const c_void; 32]>();
        let function = (*table)[$number];
        let function: unsafe extern "system" fn(Object $(, $type)*) -> Result = transmute(function);
        function(object $(, $arg)*)
    }};
}

/// One reference to an object, which `Drop` gives back.
struct Held(Object);

impl Held {
    /// # Safety
    /// `object` is null or lives.
    unsafe fn new(object: Object) -> Option<Held> {
        if object.is_null() {
            return None;
        }
        // SAFETY: every object has `AddRef` there.
        unsafe { call!(object, 1) };
        Some(Held(object))
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: the reference is ours, and every object has `Release` there.
        unsafe { call!(self.0, 2) };
    }
}

/// What the program holds a pointer to. It uses it in one thread at a time (`ThreadingModel` is `Apartment`).
#[repr(C)]
struct Dialog {
    table: *const [*const c_void; 32],
    references: AtomicU32,
    saves: bool,
    /// Wine's own.
    inner: Held,
    filters: RefCell<Vec<Filter>>,
    name: RefCell<Vec<u16>>,
    ending: RefCell<Vec<u16>>,
    listeners: RefCell<Vec<(u32, Held)>>,
    /// The user picked it. `None` before, and if Wine's own dialog was shown.
    path: RefCell<Option<Vec<u16>>>,
    /// The program closed the dialog in a listener, with this.
    closed: Cell<Option<Result>>,
}

/// Functions that only Wine's own object has. All their arguments are as large as an address, or a number that is passed as one.
macro_rules! theirs {
    ($($name:ident $number:literal ($($arg:ident),*);)*) => {
        $(unsafe extern "system" fn $name(this: *const Dialog $(, $arg: usize)*) -> Result {
            // SAFETY: the program gives a pointer to a dialog, and the arguments of the function with this number.
            unsafe { call!((*this).inner.0, $number $(, $arg => usize)*) }
        })*
    };
}

theirs! {
    set_file_type_index 5 (index);
    get_file_type_index 6 (index);
    set_options 9 (options);
    get_options 10 (options);
    set_default_folder 11 (item);
    set_folder 12 (item);
    set_title 17 (title);
    set_ok_button_label 18 (label);
    set_file_name_label 19 (label);
    add_place 21 (item, place);
    set_client_guid 24 (guid);
    clear_client_data 25 ();
    set_filter 26 (filter);
    set_properties 28 (store);
    set_collected_properties 29 (list, appends);
    get_properties 30 (store);
    apply_properties 31 (item, store, window, sink);
}

struct Tables([[*const c_void; 32]; 2]);

// SAFETY: nobody changes them.
unsafe impl Sync for Tables {}

const fn dialog_table(saves: bool) -> [*const c_void; 32] {
    let mut table: [*const c_void; 32] = [
        query_interface as *const c_void,
        add_ref as *const c_void,
        release as *const c_void,
        show as *const c_void,
        set_file_types as *const c_void,
        set_file_type_index as *const c_void,
        get_file_type_index as *const c_void,
        advise as *const c_void,
        unadvise as *const c_void,
        set_options as *const c_void,
        get_options as *const c_void,
        set_default_folder as *const c_void,
        set_folder as *const c_void,
        get_folder as *const c_void,
        get_result as *const c_void,
        set_file_name as *const c_void,
        get_file_name as *const c_void,
        set_title as *const c_void,
        set_ok_button_label as *const c_void,
        set_file_name_label as *const c_void,
        get_result as *const c_void,
        add_place as *const c_void,
        set_default_extension as *const c_void,
        close as *const c_void,
        set_client_guid as *const c_void,
        clear_client_data as *const c_void,
        set_filter as *const c_void,
        get_results as *const c_void,
        get_results as *const c_void,
        set_collected_properties as *const c_void,
        get_properties as *const c_void,
        apply_properties as *const c_void,
    ];
    if saves {
        table[27] = set_save_as_item as *const c_void;
        table[28] = set_properties as *const c_void;
    }
    table
}

static TABLES: Tables = Tables([dialog_table(false), dialog_table(true)]);

unsafe extern "system" fn query_interface(
    this: *const Dialog,
    interface: *const Guid,
    object: *mut Object,
) -> Result {
    // SAFETY: the program's pointers are right, as for all functions here.
    unsafe {
        if interface.is_null() || object.is_null() {
            return E_POINTER;
        }
        let own = match (*this).saves {
            true => SAVE_DIALOG,
            false => OPEN_DIALOG,
        };
        if [UNKNOWN, MODAL_WINDOW, FILE_DIALOG, own].contains(&*interface) {
            add_ref(this);
            *object = this.cast_mut().cast();
            return OK;
        }
        // Such as `IFileDialogCustomize`: the program's own buttons, which only Wine's dialog shows.
        call!((*this).inner.0, 0, interface => *const Guid, object => *mut Object)
    }
}

unsafe extern "system" fn add_ref(this: *const Dialog) -> u32 {
    // SAFETY: the dialog lives.
    let references = unsafe { &(*this).references };
    references.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
}

unsafe extern "system" fn release(this: *const Dialog) -> u32 {
    // SAFETY: the dialog lives until the last reference is gone.
    unsafe {
        let left = (*this).references.fetch_sub(1, Ordering::AcqRel);
        if left == 1 {
            drop(Box::from_raw(this.cast_mut()));
        }
        left.wrapping_sub(1)
    }
}

unsafe extern "system" fn show(this: *const Dialog, owner: Handle) -> Result {
    // SAFETY: the program holds the dialog for as long as it is shown.
    unsafe { (*this).show(owner) }
}

/// `COMDLG_FILTERSPEC`.
#[repr(C)]
struct FileType {
    label: *const u16,
    patterns: *const u16,
}

unsafe extern "system" fn set_file_types(
    this: *const Dialog,
    count: u32,
    types: *const FileType,
) -> Result {
    // SAFETY: there are as many as the program says.
    unsafe {
        let answer = call!((*this).inner.0, 4, count => u32, types => *const FileType);
        if answer == OK && !types.is_null() {
            let types = core::slice::from_raw_parts(types, count as usize);
            let filter = |t: &FileType| Filter::new(&text(t.label), &text(t.patterns));
            (*this).filters.replace(types.iter().map(filter).collect());
        }
        answer
    }
}

unsafe extern "system" fn advise(this: *const Dialog, events: Object, key: *mut u32) -> Result {
    // SAFETY: `events` is an object, and `key` a place for a number.
    unsafe {
        let answer = call!((*this).inner.0, 7, events => Object, key => *mut u32);
        if answer == OK
            && let Some(events) = Held::new(events)
        {
            (*this).listeners.borrow_mut().push((*key, events));
        }
        answer
    }
}

unsafe extern "system" fn unadvise(this: *const Dialog, key: u32) -> Result {
    // SAFETY: the dialog lives. The listeners are let go of when none of them is in use.
    unsafe {
        let mut listeners = (*this).listeners.take();
        let gone = listeners.extract_if(.., |(of, _)| *of == key);
        let gone: Vec<_> = gone.collect();
        (*this).listeners.replace(listeners);
        drop(gone);
        call!((*this).inner.0, 8, key => u32)
    }
}

/// The folder of the picked file.
unsafe extern "system" fn get_folder(this: *const Dialog, item: *mut Object) -> Result {
    // SAFETY: `item` is a place for a pointer.
    unsafe {
        let path = (*this).path.borrow().clone();
        let Some(mut path) = path else {
            return call!((*this).inner.0, 13, item => *mut Object);
        };
        path.truncate(offsets(&path).0);
        new_item(path, item)
    }
}

/// `GetCurrentSelection` too, which a listener may ask for.
unsafe extern "system" fn get_result(this: *const Dialog, item: *mut Object) -> Result {
    // SAFETY: `item` is a place for a pointer.
    unsafe {
        let path = (*this).path.borrow().clone();
        match path {
            Some(path) => new_item(path, item),
            None => call!((*this).inner.0, 20, item => *mut Object),
        }
    }
}

/// `GetSelectedItems` too.
unsafe extern "system" fn get_results(this: *const Dialog, items: *mut Object) -> Result {
    // SAFETY: `items` is a place for a pointer.
    unsafe {
        let path = (*this).path.borrow().clone();
        let Some(path) = path else {
            return call!((*this).inner.0, 27, items => *mut Object);
        };
        if items.is_null() {
            return E_POINTER;
        }
        *items = null_mut();
        with_list(path, |list| {
            SHCreateShellItemArrayFromIDLists(1, &list, items)
        })
    }
}

unsafe extern "system" fn set_file_name(this: *const Dialog, name: *const u16) -> Result {
    // SAFETY: `name` ends with a zero.
    unsafe {
        (*this).name.replace(text(name));
        call!((*this).inner.0, 15, name => *const u16)
    }
}

unsafe extern "system" fn get_file_name(this: *const Dialog, name: *mut *mut u16) -> Result {
    // SAFETY: `name` is a place for a pointer, and the program frees the text.
    unsafe {
        let path = (*this).path.borrow().clone();
        let Some(path) = path else {
            return call!((*this).inner.0, 16, name => *mut *mut u16);
        };
        if name.is_null() {
            return E_POINTER;
        }
        let units = path.get(offsets(&path).0..).unwrap_or_default();
        let len = units.len().saturating_add(1).saturating_mul(2);
        let copy = CoTaskMemAlloc(len).cast::<u16>();
        *name = copy;
        if copy.is_null() {
            return E_FAIL;
        }
        for (at, unit) in units.iter().chain(&[0]).enumerate() {
            copy.add(at).write(*unit);
        }
        OK
    }
}

unsafe extern "system" fn set_default_extension(this: *const Dialog, ending: *const u16) -> Result {
    // SAFETY: `ending` ends with a zero.
    unsafe {
        (*this).ending.replace(text(ending));
        call!((*this).inner.0, 22, ending => *const u16)
    }
}

unsafe extern "system" fn close(this: *const Dialog, how: Result) -> Result {
    // SAFETY: the dialog lives.
    unsafe {
        (*this).closed.set(Some(how));
        call!((*this).inner.0, 23, how => Result)
    }
}

/// The file that the program has open already.
unsafe extern "system" fn set_save_as_item(this: *const Dialog, item: Object) -> Result {
    // SAFETY: `item` is a shell item. `GetDisplayName` gives a text for us to free. 0 is the name in its folder.
    unsafe {
        let mut name = null_mut::<u16>();
        if !item.is_null() && call!(item, 5, 0 => u32, &mut name => *mut *mut u16) == OK {
            (*this).name.replace(text(name));
            CoTaskMemFree(name.cast());
        }
        call!((*this).inner.0, 27, item => Object)
    }
}

impl Dialog {
    fn show(&self, owner: Handle) -> Result {
        self.path.replace(None);
        self.closed.set(None);
        let mut options = 0u32;
        let mut index = 0u32;
        // SAFETY: both are places for a number.
        let asked = unsafe {
            call!(self.inner.0, 6, &mut index => *mut u32);
            call!(self.inner.0, 10, &mut options => *mut u32)
        };
        let answer = match asked == OK && options & FOLDERS == 0 {
            true => ask(&self.question(index), owner),
            // The desktop gives no whole folder to an app.
            false => Picked::Failed,
        };
        match answer {
            Picked::File(path) => {
                self.path.replace(Some(path));
            }
            Picked::Cancelled => return CANCELLED,
            // SAFETY: `owner` is a window or null.
            Picked::Failed => return unsafe { call!(self.inner.0, 3, owner => Handle) },
        }
        // They may say no, which leaves Windows' dialog open. The desktop's is closed, so that the user has to begin again.
        let listeners: Vec<Held> = {
            let listeners = self.listeners.borrow();
            // SAFETY: `self` holds them.
            let all = listeners
                .iter()
                .filter_map(|(_, events)| unsafe { Held::new(events.0) });
            all.collect()
        };
        for events in &listeners {
            let this: *const Dialog = self;
            // SAFETY: a listener has `OnFileOk` there.
            let answer = unsafe { call!(events.0, 3, this => *const Dialog) };
            if let Some(how) = self.closed.get() {
                return how;
            }
            if answer == FALSE {
                self.path.replace(None);
                return CANCELLED;
            }
        }
        OK
    }

    fn question(&self, index: u32) -> Question {
        let filters = self.filters.borrow();
        let filter = filters.get((index as usize).saturating_sub(1));
        let name = match self.saves {
            true => with_ending(file_name(&self.name.borrow()), &self.ending.borrow()),
            false => String::new(),
        };
        Question {
            saves: self.saves,
            name,
            filter: filter.cloned().unwrap_or_default(),
        }
    }
}

/// `path` as the shell names it. The file does not have to be there.
fn with_list(mut path: Vec<u16>, use_list: impl FnOnce(Object) -> Result) -> Result {
    path.push(0);
    // SAFETY: the path ends with a zero.
    let list = unsafe { SHSimpleIDListFromPath(path.as_ptr()) };
    if list.is_null() {
        return E_FAIL;
    }
    let answer = use_list(list);
    // SAFETY: it is ours.
    unsafe { ILFree(list) };
    answer
}

/// # Safety
/// `item` is null or a place for a pointer.
unsafe fn new_item(path: Vec<u16>, item: *mut Object) -> Result {
    if item.is_null() {
        return E_POINTER;
    }
    // SAFETY: the list lives during the call.
    with_list(path, |list| unsafe {
        *item = null_mut();
        SHCreateItemFromIDList(list, &SHELL_ITEM, item)
    })
}

/// Makes the dialogs. One for each kind, for as long as the library is loaded.
#[repr(C)]
struct Factory {
    table: &'static FactoryTable,
    saves: bool,
}

#[repr(C)]
struct FactoryTable {
    query_interface: unsafe extern "system" fn(*const Factory, *const Guid, *mut Object) -> Result,
    add_ref: extern "system" fn(*const Factory) -> u32,
    release: extern "system" fn(*const Factory) -> u32,
    create: unsafe extern "system" fn(*const Factory, Object, *const Guid, *mut Object) -> Result,
    lock: extern "system" fn(*const Factory, i32) -> Result,
}

static FACTORY_TABLE: FactoryTable = FactoryTable {
    query_interface: query_factory,
    add_ref: hold_factory,
    release: hold_factory,
    create,
    lock: lock_factory,
};

static FACTORIES: [Factory; 2] = [
    Factory {
        table: &FACTORY_TABLE,
        saves: false,
    },
    Factory {
        table: &FACTORY_TABLE,
        saves: true,
    },
];

unsafe extern "system" fn query_factory(
    this: *const Factory,
    interface: *const Guid,
    object: *mut Object,
) -> Result {
    // SAFETY: the program's pointers are right.
    unsafe {
        if interface.is_null() || object.is_null() {
            return E_POINTER;
        }
        let is_ours = [UNKNOWN, CLASS_FACTORY].contains(&*interface);
        *object = match is_ours {
            true => this.cast_mut().cast(),
            false => null_mut(),
        };
        match is_ours {
            true => OK,
            false => E_NOINTERFACE,
        }
    }
}

extern "system" fn hold_factory(_: *const Factory) -> u32 {
    1
}

extern "system" fn lock_factory(_: *const Factory, _: i32) -> Result {
    OK
}

unsafe extern "system" fn create(
    this: *const Factory,
    outer: Object,
    interface: *const Guid,
    object: *mut Object,
) -> Result {
    // SAFETY: the program's pointers are right.
    unsafe {
        if object.is_null() {
            return E_POINTER;
        }
        *object = null_mut();
        if !outer.is_null() {
            return CLASS_E_NOAGGREGATION;
        }
        let saves = (*this).saves;
        let (class, own) = match saves {
            true => (SAVE_CLASS, SAVE_DIALOG),
            false => (OPEN_CLASS, OPEN_DIALOG),
        };
        let mut factory = null_mut();
        let found = wines_class(&class, &CLASS_FACTORY, &mut factory);
        if found != OK {
            return found;
        }
        let factory = Held(factory);
        let mut inner = null_mut();
        let made = call!(factory.0, 3, null_mut() => Object, &own => *const Guid, &mut inner => *mut Object);
        if made != OK {
            return made;
        }
        let [open, save] = &TABLES.0;
        let dialog = Box::into_raw(Box::new(Dialog {
            table: if saves { save } else { open },
            references: AtomicU32::new(1),
            saves,
            inner: Held(inner),
            filters: RefCell::default(),
            name: RefCell::default(),
            ending: RefCell::default(),
            listeners: RefCell::default(),
            path: RefCell::default(),
            closed: Cell::default(),
        }));
        let answer = query_interface(dialog, interface, object);
        release(dialog);
        answer
    }
}

/// # Safety
/// `object` is a place for a pointer.
unsafe fn wines_class(class: *const Guid, interface: *const Guid, object: *mut Object) -> Result {
    let Some(function) = wine(c"DllGetClassObject") else {
        return E_UNEXPECTED;
    };
    // SAFETY: this is the function's type.
    unsafe {
        let function: unsafe extern "system" fn(*const Guid, *const Guid, *mut Object) -> Result =
            transmute(function);
        function(class, interface, object)
    }
}

/// # Safety
/// As Microsoft documents it.
#[unsafe(no_mangle)]
unsafe extern "system" fn DllGetClassObject(
    class: *const Guid,
    interface: *const Guid,
    object: *mut Object,
) -> Result {
    let [open, save] = &FACTORIES;
    // SAFETY: the caller's pointers are right.
    unsafe {
        match class.as_ref() {
            Some(&OPEN_CLASS) => query_factory(open, interface, object),
            Some(&SAVE_CLASS) => query_factory(save, interface, object),
            _ => wines_class(class, interface, object),
        }
    }
}
