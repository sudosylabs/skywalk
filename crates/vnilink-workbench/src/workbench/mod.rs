// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The window owns the titlebar, the tab service and the commands that act on them.
//! F6 and Shift+F6 visit the tabs, any pending host decisions and the active view's
//! parts. Pairing has its own modal sheet above the workbench.

pub mod camera;
pub mod files;
pub mod remote;
pub mod tabs;
pub mod terminal;
mod texture;
pub mod titlebar;

mod activity;

use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement, IntoElement,
    MouseMoveEvent, ParentElement, Pixels, Render, Role, StatefulInteractiveElement as _, Styled,
    Subscription, Window, actions, div, prelude::FluentBuilder as _, px,
};

use self::{
    tabs::{Part, TabService, TabsChanged},
    titlebar::Titlebar,
};
use crate::{
    app::{
        ExportDiagnostics, Minimize, OpenInvitation, OpenLogsFolder, OpenSettings, PairComputer,
        ToggleFullScreen, Zoom,
    },
    engine::Engine,
    home::{self, Home, pages::PageId},
    pairing::{Pairing, sheet::PairingSheet},
    theme::Theme,
};

actions!(
    workbench,
    [
        CloseTab,
        /// Moves the keyboard to the window's next part.
        FocusNextPart,
        /// Moves the keyboard to the window's previous part.
        FocusPreviousPart,
    ]
);

/// The key context the workbench's bindings apply in.
pub const KEY_CONTEXT: &str = "Workbench";

pub struct Workbench {
    tabs: Entity<TabService>,
    titlebar: Entity<Titlebar>,
    host_activity: FocusHandle,
    pairing: Entity<PairingSheet>,
    /// In full screen the titlebar is hidden, and shown over the view while the pointer is
    /// at the top of the screen.
    titlebar_shown: bool,
    /// F6 must first mount the full-screen tab list before walking its tab stops.
    focus_titlebar: bool,
    _tabs_changed: Subscription,
    _engine: Subscription,
    _pairing: Subscription,
    _activation: Subscription,
    _closed: Subscription,
}

impl Workbench {
    /// The window's tabs.
    pub fn tabs(&self) -> &Entity<TabService> {
        &self.tabs
    }

    /// Opens with Home on `page`.
    pub fn new(page: PageId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let tabs = cx.new(|_| TabService::new());
        let home = cx.new(|cx| Home::new(tabs.downgrade(), page, cx));
        tabs::open(&tabs, home, window, cx);
        let titlebar = cx.new(|cx| Titlebar::new(tabs.clone(), cx));
        let subscription = cx.subscribe(&tabs, |_, _, _: &TabsChanged, cx| cx.notify());
        let engine = cx.observe(&Engine::global(cx), |_, _, cx| cx.notify());
        let pairing = cx.new(|cx| PairingSheet::new(window, cx));
        let shown = cx.observe(&Pairing::global(cx), |_, pairing, cx| {
            if pairing.read(cx).is_shown() {
                activity::withdraw(cx);
            }
            cx.notify();
        });
        let activation = cx.observe_window_activation(window, |_, window, cx| {
            if !window.is_window_active() {
                activity::withdraw(cx);
            }
        });
        let id = window.window_handle().window_id();
        let closed = cx.on_window_closed(move |cx, closed| {
            if closed == id {
                activity::withdraw(cx);
            }
        });
        Self {
            tabs,
            titlebar,
            host_activity: cx.focus_handle(),
            pairing,
            _pairing: shown,
            _activation: activation,
            _closed: closed,
            titlebar_shown: false,
            focus_titlebar: false,
            _tabs_changed: subscription,
            _engine: engine,
        }
    }

    /// Host requests and cancellation sit between the titlebar and the current view.
    fn parts(&self, cx: &App) -> Vec<Part> {
        let mut parts = vec![self.titlebar.read(cx).part()];
        if activity::present(cx) {
            parts.push(Part::Within(self.host_activity.clone()));
        }
        if let Some(tab) = self.tabs.read(cx).active() {
            parts.extend(tab.parts(cx));
        }
        parts
    }

    /// Moves the keyboard `step` parts on, wrapping; from outside every part, F6 starts at
    /// the first and Shift+F6 at the last.
    fn focus_part(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let parts = self.parts(cx);
        let count = parts.len() as isize;
        let next = match parts
            .iter()
            .position(|part| part.contains_focus(window, cx))
        {
            Some(current) => (current as isize + step).rem_euclid(count),
            None if step > 0 => 0,
            None => count - 1,
        };
        if next == 0 && window.is_fullscreen() && !self.titlebar_shown && !activity::present(cx) {
            self.focus_titlebar = true;
            cx.notify();
        } else {
            parts[next as usize].focus(window, cx);
        }
    }

    fn close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.tabs.read(cx).active().map(|tab| tab.id()) else {
            return;
        };
        self.tabs.update(cx, |tabs, cx| tabs.close(id, window, cx));
    }
}

impl Render for Workbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.tabs.read(cx).active().map(|tab| tab.view());
        let notices = activity::notices(&self.host_activity, cx);
        // Keep the titlebar in the layout while local decisions are visible.
        // An overlay could hide Cancel or move it while someone is reaching for it.
        let overlay_titlebar = window.is_fullscreen() && notices.is_none();
        if !overlay_titlebar {
            self.titlebar_shown = false;
        }
        let pairing = Pairing::global(cx)
            .read(cx)
            .is_shown()
            .then(|| self.pairing.clone());
        let focus_titlebar = std::mem::take(&mut self.focus_titlebar) && pairing.is_none();
        let titlebar = self.titlebar.read(cx).part();
        let show_titlebar =
            self.titlebar_shown || focus_titlebar || titlebar.contains_focus(window, cx);
        if focus_titlebar {
            let previous = window.focused(cx);
            window.defer(cx, move |window, cx| {
                if window.focused(cx) == previous {
                    titlebar.focus(window, cx);
                }
            });
        }
        let theme = Theme::get(cx);
        div()
            .relative()
            .key_context(KEY_CONTEXT)
            .when(pairing.is_none(), |root| {
                root.on_action(cx.listener(Self::close_tab))
                    .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
                        home::show_page(&this.tabs, PageId::General, window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &FocusNextPart, window, cx| {
                        this.focus_part(1, window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &FocusPreviousPart, window, cx| {
                        this.focus_part(-1, window, cx)
                    }))
                    .on_action(cx.listener(|_, _: &PairComputer, _, cx| {
                        Pairing::global(cx).update(cx, |pairing, cx| pairing.show(cx))
                    }))
                    .on_action(cx.listener(|_, _: &OpenInvitation, _, cx| {
                        Pairing::global(cx).update(cx, |pairing, cx| pairing.choose_invitation(cx))
                    }))
            })
            .on_action(|_: &Minimize, window, _| window.minimize_window())
            .on_action(|_: &Zoom, window, _| window.zoom_window())
            .on_action(|_: &ToggleFullScreen, window, _| window.toggle_fullscreen())
            .when(overlay_titlebar, |root| {
                root.on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                    let shown = titlebar_shown_at(event.position.y, this.titlebar_shown);
                    if shown != this.titlebar_shown {
                        this.titlebar_shown = shown;
                        cx.notify();
                    }
                }))
            })
            .on_action(|_: &ExportDiagnostics, window, cx| crate::diagnostics::export(window, cx))
            .on_action(|_: &OpenLogsFolder, window, cx| {
                crate::diagnostics::open_logs_folder(window, cx)
            })
            .flex()
            .flex_col()
            .size_full()
            // The chrome, once, under the whole window: the titlebar and Home's sidebar draw
            // no fill of their own, and every view below them paints its own opaque surface.
            .bg(theme.chrome())
            .text_color(theme.colors.text)
            .font_family(theme.font_family)
            .child(
                div()
                    .id("workbench-content")
                    .flex()
                    .flex_col()
                    .size_full()
                    .when(pairing.is_some(), |content| {
                        content
                            .role(Role::Group)
                            .a11y_synthetic_children(|tree| tree.parent_node().set_hidden())
                    })
                    .when(!overlay_titlebar, |content| {
                        content.child(self.titlebar.clone())
                    })
                    .children(notices)
                    .child(div().flex_1().min_h_0().children(active)),
            )
            .when(overlay_titlebar && show_titlebar, |root| {
                root.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .bg(theme.chrome())
                        .child(self.titlebar.clone()),
                )
            })
            .children(pairing)
    }
}

/// Whether a full-screen window shows its titlebar with the pointer at `y`: once the pointer
/// reaches the top edge, until it leaves the titlebar.
fn titlebar_shown_at(y: Pixels, shown: bool) -> bool {
    y <= REVEAL_EDGE || (shown && y <= crate::theme::size::TITLEBAR)
}

/// How close to the top of the screen the pointer brings a full-screen titlebar back.
const REVEAL_EDGE: Pixels = px(2.);

#[cfg(test)]
mod tests {
    use gpui_kit::{KeyBinding, TestAppContext};

    use super::*;
    use crate::{
        computers::{Devices, Sample},
        platform::Platform,
        theme::Scheme,
        workbench::remote::RemoteTab,
    };

    #[test]
    fn a_full_screen_titlebar_shows_from_the_top_edge_until_the_pointer_leaves_it() {
        let titlebar = crate::theme::size::TITLEBAR;
        assert!(!titlebar_shown_at(px(40.), false));
        assert!(titlebar_shown_at(px(0.), false));
        assert!(titlebar_shown_at(titlebar - px(1.), true));
        assert!(!titlebar_shown_at(titlebar + px(1.), true));
    }

    fn devices_window(
        cx: &mut TestAppContext,
    ) -> (Entity<Workbench>, &mut gpui_kit::VisualTestContext) {
        use gpui_kit::base::Root;

        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::language::english(cx);
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            crate::settings::Settings::set_for_test(cx);
            cx.bind_keys(crate::app::key_bindings(Platform::CURRENT));
            let engine = cx.new(|_| Engine::sample(Sample::List));
            Engine::set_global(engine, cx);
            let pairing = cx.new(Pairing::new);
            Pairing::set_global(pairing, cx);
        });
        let (root, cx) = cx.add_window_view(|window, cx| {
            let workbench = cx.new(|cx| Workbench::new(PageId::Devices, window, cx));
            Root::new(workbench, window, cx)
        });
        let workbench = cx.update(|_, cx| {
            root.read(cx)
                .view()
                .clone()
                .downcast::<Workbench>()
                .unwrap()
        });
        (workbench, cx)
    }

    #[gpui::test]
    fn f6_reveals_full_screen_tabs_without_a_pointer(cx: &mut TestAppContext) {
        use gpui_kit::base::test_support::snapshots;

        let (_, cx) = devices_window(cx);
        cx.update(|window, _| window.toggle_fullscreen());
        cx.run_until_parked();
        let home = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                assert!(window.is_fullscreen());
                snapshots(window)
                    .iter()
                    .find(|el| el.label() == Some("Home"))
                    .and_then(|el| el.focused())
            })
        };
        assert_eq!(home(cx), None);
        cx.simulate_keystrokes("f6");
        assert_eq!(home(cx), Some(true));
        cx.simulate_keystrokes("f6");
        assert_eq!(home(cx), None, "focus has moved into Devices");
        cx.simulate_keystrokes("shift-f6");
        assert_eq!(home(cx), Some(true));
    }

    #[gpui::test]
    fn full_screen_host_actions_stay_below_tabs_and_name_every_peer(cx: &mut TestAppContext) {
        use gpui_kit::{base::test_support::snapshots, size};
        let (_, cx) = devices_window(cx);
        cx.simulate_resize(size(px(1024.), px(720.)));
        let Devices::Ready(devices) = Sample::List.devices() else {
            unreachable!("the list sample is ready");
        };
        cx.update(|window, cx| {
            window.activate_window();
            window.toggle_fullscreen();
            Engine::global(cx).update(cx, |engine, cx| {
                engine.activity.peers = vec![
                    (7, devices[0].id.to_string()),
                    (9, devices[1].id.to_string()),
                ];
                engine
                    .activity
                    .notices
                    .push(vnilink_app::domain::ScheduledSystemAction {
                        operation_id: 1,
                        action: vnilink_app::domain::SystemAction::Restart,
                        endpoint_id: devices[0].id.to_string(),
                        remaining_ms: 20_000,
                    });
                engine
                    .activity
                    .requests
                    .push(vnilink_app::domain::AdmissionRequest {
                        id: 2,
                        endpoint_id: devices[1].id.to_string(),
                        remaining: std::time::Duration::from_secs(30),
                    });
                cx.notify();
            });
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("f6 f6");
        let cancel = "Cancel the restart requested by Studio Mac";
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(window.is_fullscreen());
            let elements = snapshots(window);
            let control = |label: &str| {
                elements
                    .iter()
                    .find(|element| {
                        element
                            .label()
                            .is_some_and(|text| text.replace(['\u{2068}', '\u{2069}'], "") == label)
                    })
                    .unwrap_or_else(|| panic!("missing control {label}"))
            };
            assert_eq!(control(cancel).focused(), Some(true));
            assert!(control(cancel).bounds().top() >= crate::theme::size::TITLEBAR);
            assert!(
                control("Decline the request from Build box").bounds().top()
                    > control(cancel).bounds().bottom()
            );
            assert!(
                control("Disconnect Studio Mac").bounds().top()
                    < control("Disconnect Build box").bounds().top()
            );
        });
        cx.simulate_keystrokes("tab");
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(snapshots(window).iter().any(|el| el.focused() == Some(true)
                && el.label().is_some_and(|label| label.starts_with("Decline"))));
        });
    }

    #[gpui::test]
    fn opening_and_navigating_tabs_reveals_their_names_and_services(cx: &mut TestAppContext) {
        use crate::workbench::terminal::{Sample as TerminalSample, TerminalTab};
        use gpui_kit::{base::test_support::snapshots, size};

        let (workbench, cx) = devices_window(cx);
        let Devices::Ready(devices) = Sample::List.devices() else {
            unreachable!("the list sample is ready");
        };
        cx.simulate_resize(size(px(720.), px(480.)));
        cx.update(|window, cx| {
            let tabs = workbench.read(cx).tabs.clone();
            for device in &devices {
                tabs::open_new(&tabs, window, cx, |window, cx| {
                    TerminalTab::sample(device.clone(), TerminalSample::Live, window, cx)
                });
            }
            tabs::open_new(&tabs, window, cx, |window, cx| {
                RemoteTab::sample(
                    devices[0].clone(),
                    crate::desktop::Phase::Waiting,
                    window,
                    cx,
                )
            });
        });
        let visible = |cx: &mut gpui_kit::VisualTestContext, label: &str, focus| {
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                let tab = snapshots(window)
                    .into_iter()
                    .find(|el| {
                        el.label()
                            .is_some_and(|text| text.replace(['\u{2068}', '\u{2069}'], "") == label)
                    })
                    .unwrap_or_else(|| panic!("missing tab {label}"));
                assert_eq!(tab.focused(), Some(focus), "{label}");
                tab.bounds().left() >= px(0.)
                    && tab.bounds().right() <= window.viewport_size().width
            })
        };
        assert!(visible(cx, "Studio Mac, Remote Desktop", false));
        cx.simulate_keystrokes("f6");
        assert!(visible(cx, "Studio Mac, Remote Desktop", true));
        cx.simulate_keystrokes("home");
        assert!(visible(cx, "Home", true));
        cx.simulate_keystrokes("right");
        assert!(visible(cx, "Studio Mac, Terminal", true));
        cx.simulate_keystrokes("end");
        assert!(visible(cx, "Studio Mac, Remote Desktop", true));
    }

    #[gpui::test]
    fn pairing_keeps_keyboard_focus_through_step_changes_and_returns_it_to_devices(
        cx: &mut TestAppContext,
    ) {
        use gpui_kit::{
            Modifiers,
            base::{Root, active_focus_trap, test_support::snapshots},
            px, size,
        };

        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::language::english(cx);
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            crate::settings::Settings::set_for_test(cx);
            cx.bind_keys([KeyBinding::new(
                "escape",
                crate::pairing::sheet::Dismiss,
                Some(crate::pairing::sheet::KEY_CONTEXT),
            )]);
            let engine = cx.new(|_| Engine::sample(Sample::List));
            Engine::set_global(engine, cx);
            let pairing = cx.new(Pairing::new);
            Pairing::set_global(pairing, cx);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let workbench = cx.new(|cx| Workbench::new(PageId::Devices, window, cx));
            Root::new(workbench, window, cx)
        });
        cx.simulate_resize(size(px(1280.), px(800.)));
        let opener = cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            snapshots(window)
                .into_iter()
                .find(|element| element.label() == Some("Pair a computer"))
                .expect("Devices offers pairing")
                .bounds()
                .center()
        });
        cx.simulate_click(opener, Modifiers::none());
        for key in [
            "tab",
            "tab",
            "tab",
            "tab",
            "shift-tab",
            "shift-tab",
            "shift-tab",
            "shift-tab",
        ] {
            cx.simulate_keystrokes(key);
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                let dialog = active_focus_trap(window, cx).expect("pairing is modal");
                assert!(
                    dialog.contains_focused(window, cx),
                    "{key} keeps keyboard focus in pairing"
                );
            });
        }
        cx.update(|_, cx| {
            Pairing::global(cx).update(cx, |pairing, cx| {
                pairing.show_sample(crate::pairing::Sample::Confirm, cx)
            });
        });
        cx.simulate_keystrokes("tab");
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(
                snapshots(window)
                    .iter()
                    .any(|el| el.label() == Some("Close") && el.focused() == Some(true)),
                "Tab reaches the confirmation's Close button"
            );
        });
        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(
                !Pairing::global(cx).read(cx).is_shown(),
                "Escape dismisses confirmation"
            );
            assert!(
                snapshots(window)
                    .iter()
                    .any(|el| el.label() == Some("Pair a computer") && el.focused() == Some(true)),
                "the initiating Devices button regains focus"
            );
        });
    }

    #[gpui::test]
    fn f6_moves_between_the_parts_and_the_arrows_between_device_cards(cx: &mut TestAppContext) {
        use gpui_kit::{
            base::{Root, test_support::snapshots},
            px, size,
        };

        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::language::english(cx);
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            crate::settings::Settings::set_for_test(cx);
            cx.bind_keys([
                KeyBinding::new("f6", FocusNextPart, Some(KEY_CONTEXT)),
                KeyBinding::new("shift-f6", FocusPreviousPart, Some(KEY_CONTEXT)),
            ]);
            let engine = cx.new(|_| Engine::sample(Sample::List));
            Engine::set_global(engine, cx);
            let pairing = cx.new(Pairing::new);
            Pairing::set_global(pairing, cx);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let workbench = cx.new(|cx| Workbench::new(PageId::Devices, window, cx));
            Root::new(workbench, window, cx)
        });
        cx.simulate_resize(size(px(1280.), px(800.)));
        // What has the keyboard after each key: the start of its screen-reader label.
        let mut story = Vec::new();
        for key in [
            "f6", "f6", "f6", "f6", "shift-f6", "tab", "tab", "right", "down", "end", "up", "tab",
        ] {
            cx.simulate_keystrokes(key);
            let focused = cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                snapshots(window)
                    .iter()
                    .filter(|element| element.focused() == Some(true))
                    .filter_map(|element| element.label().map(str::to_owned))
                    .collect::<Vec<_>>()
                    .join(" | ")
            });
            let focused = focused.replace(['\u{2068}', '\u{2069}'], "");
            story.push(format!(
                "{key}: {}",
                focused.split(',').next().unwrap_or("")
            ));
        }
        assert_eq!(
            story,
            [
                "f6: Home",
                "f6: Devices",
                "f6: All",
                "f6: Home",
                "shift-f6: All",
                "tab: Pair a computer",
                "tab: Studio Mac",
                "right: Build box",
                "down: Build box",
                "end: Living-room PC",
                "up: Studio Mac",
                "tab: Home",
            ],
            "F6 visits the tabs, the sidebar and the page; the grid is one tab stop"
        );
    }

    #[gpui::test]
    fn f6_goes_to_a_controlled_computer_but_moves_on_from_its_session_bar(cx: &mut TestAppContext) {
        use gpui_kit::{
            Focusable,
            base::{Root, test_support::snapshots},
        };

        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::language::english(cx);
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            crate::settings::Settings::set_for_test(cx);
            cx.bind_keys(crate::app::key_bindings(Platform::CURRENT));
            let engine = cx.new(|_| Engine::sample(Sample::List));
            Engine::set_global(engine, cx);
            let pairing = cx.new(Pairing::new);
            Pairing::set_global(pairing, cx);
        });
        let (root, cx) = cx.add_window_view(|window, cx| {
            let workbench = cx.new(|cx| Workbench::new(PageId::Devices, window, cx));
            Root::new(workbench, window, cx)
        });
        let Devices::Ready(devices) = Sample::List.devices() else {
            unreachable!("the list sample is ready");
        };
        let remote = cx.update(|window, cx| {
            let workbench = root
                .read(cx)
                .view()
                .clone()
                .downcast::<Workbench>()
                .unwrap();
            let tabs = workbench.read(cx).tabs.clone();
            tabs::open_new(&tabs, window, cx, |window, cx| {
                RemoteTab::sample(devices[0].clone(), crate::desktop::Phase::Live, window, cx)
            })
        });
        let picture_has_keys = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                remote.read(cx).focus_handle(cx).is_focused(window)
            })
        };
        assert!(picture_has_keys(cx), "an opened desktop has the keyboard");
        cx.simulate_keystrokes("f6");
        assert!(picture_has_keys(cx), "F6 belongs to the other computer");

        cx.simulate_keystrokes(crate::workbench::remote::release_keys(Platform::CURRENT));
        cx.simulate_keystrokes("f6");
        let tab_has_keys = cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            snapshots(window).iter().any(|element| {
                element.focused() == Some(true)
                    && element
                        .label()
                        .is_some_and(|label| label.contains("Studio Mac"))
            })
        });
        assert!(
            tab_has_keys,
            "from the session bar, F6 moves to the titlebar's tabs"
        );
    }

    #[gpui::test]
    fn close_tab_closes_the_remote_tab_and_returns_to_home(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::language::english(cx);
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            crate::settings::Settings::set_for_test(cx);
            cx.bind_keys([KeyBinding::new("cmd-w", CloseTab, Some(KEY_CONTEXT))]);
            let engine = cx.new(|_| Engine::sample(Sample::List));
            Engine::set_global(engine, cx);
            let pairing = cx.new(crate::pairing::Pairing::new);
            crate::pairing::Pairing::set_global(pairing, cx);
        });
        let (workbench, cx) =
            cx.add_window_view(|window, cx| Workbench::new(PageId::Devices, window, cx));
        let Devices::Ready(devices) = Sample::List.devices() else {
            unreachable!("the list sample is ready");
        };
        let tabs = cx.update(|_, cx| workbench.read(cx).tabs.clone());
        let labels = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|_, cx| {
                let service = tabs.read(cx);
                service
                    .tabs()
                    .iter()
                    .map(|tab| {
                        let star = if service.is_active(tab.id()) { "*" } else { "" };
                        format!("{star}{}", tab.label(cx))
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            })
        };
        let device = devices[0].clone();
        let name = device.name.clone();
        cx.update(|window, cx| {
            tabs::open_new(&tabs, window, cx, |window, cx| {
                RemoteTab::new(device, window, cx)
            });
        });
        cx.run_until_parked();
        let opened = labels(cx);
        cx.simulate_keystrokes("cmd-w");
        cx.run_until_parked();
        assert_eq!(
            [opened, labels(cx)],
            [format!("Home *{name}"), "*Home".into()]
        );
    }

    #[gpui::test]
    fn opening_settings_keeps_a_pending_edit_bound_to_the_page_being_left(cx: &mut TestAppContext) {
        use std::time::Duration;

        use crate::settings::Settings;
        use gpui_kit::{Modifiers, base::test_support::snapshots, px, size};

        let folder = tempfile::tempdir().expect("a temporary settings profile");
        let path = folder.path().join("settings.json");
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::language::english(cx);
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            let settings = cx.new(|_| Settings::load(path.clone()));
            Settings::set_global(settings, cx);
            let engine = cx.new(|_| Engine::sample(Sample::List));
            Engine::set_global(engine, cx);
            let pairing = cx.new(Pairing::new);
            Pairing::set_global(pairing, cx);
        });
        let (_, cx) =
            cx.add_window_view(|window, cx| Workbench::new(PageId::Recording, window, cx));
        cx.simulate_resize(size(px(1280.), px(800.)));
        let field = cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            snapshots(window)
                .into_iter()
                .find(|element| element.visible() && element.label() == Some("File length"))
                .expect("the Recording page's file length field")
                .bounds()
                .center()
        });
        cx.simulate_click(field, Modifiers::none());
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-a"
        } else {
            "ctrl-a"
        });
        cx.simulate_input("90");
        assert!(
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                snapshots(window).iter().any(|element| {
                    element.label() == Some("File length") && element.value() == Some("90")
                })
            }),
            "the typed draft belongs to Recording"
        );
        cx.dispatch_action(OpenSettings);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();

        assert!(
            cx.update(|window, _| {
                snapshots(window).iter().any(|element| {
                    element.label() == Some("General") && element.selected() == Some(true)
                })
            }),
            "the Settings action selects General"
        );
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(
            Settings::load(path).get().recording.file_minutes.get(),
            90,
            "the pending edit still reaches the Recording setting after General opens"
        );
    }

    #[gpui::test]
    fn admission_requests_are_asked_one_at_a_time_and_one_that_ended_is_not_asked(
        cx: &mut TestAppContext,
    ) {
        let engine = cx.update(|cx| {
            crate::language::english(cx);
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            crate::settings::Settings::set_for_test(cx);
            let engine = cx.new(|_| Engine::sample(Sample::List));
            Engine::set_global(engine.clone(), cx);
            let pairing = cx.new(crate::pairing::Pairing::new);
            crate::pairing::Pairing::set_global(pairing, cx);
            engine
        });
        engine.update(cx, |engine, _| {
            engine.activity.requests = (1..=3)
                .map(|id| vnilink_app::domain::AdmissionRequest {
                    id,
                    endpoint_id: "studio".into(),
                    remaining: std::time::Duration::from_secs(30),
                })
                .collect();
        });
        let (_workbench, cx) =
            cx.add_window_view(|window, cx| Workbench::new(PageId::Devices, window, cx));
        let asking = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|_, cx| {
                engine
                    .read(cx)
                    .activity
                    .requests
                    .first()
                    .map(|request| request.id)
            })
        };
        assert_eq!(asking(cx), Some(1));
        engine.update(cx, |engine, cx| {
            engine.activity.requests.retain(|request| request.id == 2);
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(asking(cx), Some(2));
        assert!(!cx.has_pending_prompt());
    }
}
