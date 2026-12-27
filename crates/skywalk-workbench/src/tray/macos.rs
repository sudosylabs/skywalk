// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The `NSStatusItem` behind the menu bar icon. A chosen item is only sent down a channel, so
//! AppKit's callback never enters the application while it is busy.

use std::cell::RefCell;

use futures::channel::mpsc::UnboundedSender;
use objc2::{
    AnyThread as _, DefinedClass as _, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained, sel,
};
use objc2_app_kit::{NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem};
use objc2_foundation::{NSData, NSObject, NSSize, NSString};

use super::{Command, Entry, State};

/// The side of the icon, in points: what the menu bar draws its extras at.
const ICON: f64 = 18.;

struct Ivars {
    /// The command of each row of the menu shown, by the row's tag.
    commands: RefCell<Vec<Option<Command>>>,
    chosen: UnboundedSender<Command>,
}

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements, and the class implements no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SkywalkStatusTarget"]
    #[ivars = Ivars]
    struct Target;

    impl Target {
        #[unsafe(method(choose:))]
        fn choose(&self, item: &NSMenuItem) {
            let command = usize::try_from(item.tag())
                .ok()
                .and_then(|row| self.ivars().commands.borrow().get(row).copied().flatten());
            if let Some(command) = command {
                self.ivars().chosen.unbounded_send(command).ok();
            }
        }
    }
);

/// The menu bar is always there.
pub(super) fn reachable() -> bool {
    true
}

/// The icon in the menu bar, removed when this is dropped.
pub(super) struct StatusItem {
    item: Retained<NSStatusItem>,
    target: Retained<Target>,
    main: MainThreadMarker,
}

impl StatusItem {
    /// Adds an empty item; `None` away from the main thread.
    pub(super) fn new(chosen: UnboundedSender<Command>) -> Option<Self> {
        let main = MainThreadMarker::new()?;
        let ivars = Ivars {
            commands: RefCell::default(),
            chosen,
        };
        let target = Target::alloc(main).set_ivars(ivars);
        // SAFETY: `init` is `NSObject`'s designated initialiser.
        let target: Retained<Target> = unsafe { msg_send![super(target), init] };
        // -1 is `NSVariableStatusItemLength`: as wide as the icon.
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(-1.);
        Some(Self { item, target, main })
    }

    pub(super) fn show(&self, state: State, tip: &str, entries: &[Entry]) {
        if let Some(button) = self.item.button(self.main) {
            button.setImage(image(state).as_deref());
            button.setToolTip(Some(&NSString::from_str(tip)));
        }
        let menu = NSMenu::new(self.main);
        menu.setAutoenablesItems(false);
        let mut commands = Vec::with_capacity(entries.len());
        for (row, entry) in entries.iter().enumerate() {
            match entry {
                Entry::Separator => {
                    menu.addItem(&NSMenuItem::separatorItem(self.main));
                    commands.push(None);
                }
                Entry::Row { label, command } => {
                    let item = NSMenuItem::new(self.main);
                    item.setTitle(&NSString::from_str(label));
                    item.setEnabled(command.is_some());
                    item.setTag(row as isize);
                    // SAFETY: the target implements `choose:` with a menu item, and lives as
                    // long as the status item whose menu holds this row.
                    unsafe {
                        item.setTarget(Some(&self.target));
                        item.setAction(Some(sel!(choose:)));
                    }
                    menu.addItem(&item);
                    commands.push(*command);
                }
            }
        }
        *self.target.ivars().commands.borrow_mut() = commands;
        self.item.setMenu(Some(&menu));
    }
}

impl Drop for StatusItem {
    fn drop(&mut self) {
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
    }
}

/// The artwork of `state`, as a template image, which the menu bar tints to suit itself.
fn image(state: State) -> Option<Retained<NSImage>> {
    let svg: &[u8] = match state {
        State::Idle => include_bytes!("../../../../assets/desktop/tray/idle.svg"),
        State::Active => include_bytes!("../../../../assets/desktop/tray/active.svg"),
        State::Paused => include_bytes!("../../../../assets/desktop/tray/paused.svg"),
    };
    let image = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(svg))?;
    image.setSize(NSSize::new(ICON, ICON));
    image.setTemplate(true);
    Some(image)
}
