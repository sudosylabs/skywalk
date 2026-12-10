// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The pages Home's sidebar lists, in order, and how each is built.

use gpui_kit::{
    AnyView, App, AppContext as _, Context, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, Styled, WeakEntity, Window, div,
};

use super::{
    PanelHeader,
    devices::DevicesPage,
    settings::{self, SettingsPage},
};
use crate::{
    icons::Icon,
    language::{Label, Messages, messages},
    theme::{Theme, space, text},
    workbench::tabs::TabService,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PageId {
    Devices,
    General,
    Connection,
    Access,
    RemoteDesktop,
    Keyboard,
    Terminal,
    Audio,
    Recording,
    Power,
}

impl PageId {
    /// The page a command line names, such as `remote-desktop`.
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "devices" => Self::Devices,
            "general" => Self::General,
            "connection" => Self::Connection,
            "access" => Self::Access,
            "remote-desktop" => Self::RemoteDesktop,
            "keyboard" => Self::Keyboard,
            "terminal" => Self::Terminal,
            "audio" => Self::Audio,
            "recording" => Self::Recording,
            "power" => Self::Power,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Main,
    Settings,
}

pub struct Page {
    pub id: PageId,
    pub group: Group,
    pub title: Label,
    pub icon: Icon,
}

pub const PAGES: &[Page] = &[
    Page {
        id: PageId::Devices,
        group: Group::Main,
        title: Messages::settings_page_devices,
        icon: Icon::Computers,
    },
    Page {
        id: PageId::General,
        group: Group::Settings,
        title: Messages::settings_page_general,
        icon: Icon::Settings,
    },
    Page {
        id: PageId::Connection,
        group: Group::Settings,
        title: Messages::settings_page_connection,
        icon: Icon::Connection,
    },
    Page {
        id: PageId::Access,
        group: Group::Settings,
        title: Messages::settings_page_access_security,
        icon: Icon::Security,
    },
    Page {
        id: PageId::RemoteDesktop,
        group: Group::Settings,
        title: Messages::settings_page_remote_desktop,
        icon: Icon::RemoteDesktop,
    },
    Page {
        id: PageId::Keyboard,
        group: Group::Settings,
        title: Messages::settings_page_keyboard_mouse,
        icon: Icon::Keyboard,
    },
    Page {
        id: PageId::Terminal,
        group: Group::Settings,
        title: Messages::settings_terminal,
        icon: Icon::Terminal,
    },
    Page {
        id: PageId::Audio,
        group: Group::Settings,
        title: Messages::settings_page_audio_camera,
        icon: Icon::Audio,
    },
    Page {
        id: PageId::Recording,
        group: Group::Settings,
        title: Messages::settings_page_recording,
        icon: Icon::Recording,
    },
    Page {
        id: PageId::Power,
        group: Group::Settings,
        title: Messages::settings_page_power,
        icon: Icon::Power,
    },
];

pub fn page(id: PageId) -> &'static Page {
    PAGES
        .iter()
        .find(|page| page.id == id)
        .expect("every page is listed")
}

pub fn build(
    id: PageId,
    tabs: WeakEntity<TabService>,
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    if let Some(definition) = settings::page(id) {
        let title = (page(id).title)(messages(cx)).into();
        return cx
            .new(|cx| SettingsPage::new(definition, title, window, cx))
            .into();
    }
    match id {
        PageId::Devices => cx.new(|cx| DevicesPage::new(tabs, cx)).into(),
        _ => cx
            .new(|cx| Unbuilt {
                page: page(id),
                focus: cx.focus_handle(),
            })
            .into(),
    }
}

/// A settings page whose controls are not built yet: its title, and a line saying so.
struct Unbuilt {
    page: &'static Page,
    focus: FocusHandle,
}

impl Focusable for Unbuilt {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Unbuilt {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = &Theme::get(cx).colors;
        div()
            .id("unbuilt")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .child(PanelHeader::new((self.page.title)(messages(cx))))
            .child(
                div()
                    .p(space::S5)
                    .text_size(text::BODY)
                    .text_color(colors.text_muted)
                    .child(messages(cx).home_unbuilt()),
            )
    }
}
