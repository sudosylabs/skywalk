// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The pages Home's sidebar lists, in order, and how each is built.

use gpui_kit::{
    AnyView, App, AppContext as _, Context, FocusHandle, Focusable, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, Styled, WeakEntity, Window, div,
};

use super::{
    devices::DevicesPage,
    settings::{self, SettingsPage},
};
use crate::{
    icons::Icon,
    theme::{Theme, size, space, text},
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
    pub title: &'static str,
    pub icon: Icon,
}

pub const PAGES: &[Page] = &[
    Page {
        id: PageId::Devices,
        group: Group::Main,
        title: "Devices",
        icon: Icon::Computers,
    },
    Page {
        id: PageId::General,
        group: Group::Settings,
        title: "General",
        icon: Icon::Settings,
    },
    Page {
        id: PageId::Connection,
        group: Group::Settings,
        title: "Connection",
        icon: Icon::Connection,
    },
    Page {
        id: PageId::Access,
        group: Group::Settings,
        title: "Access & Security",
        icon: Icon::Security,
    },
    Page {
        id: PageId::RemoteDesktop,
        group: Group::Settings,
        title: "Remote Desktop",
        icon: Icon::RemoteDesktop,
    },
    Page {
        id: PageId::Keyboard,
        group: Group::Settings,
        title: "Keyboard & Mouse",
        icon: Icon::Keyboard,
    },
    Page {
        id: PageId::Terminal,
        group: Group::Settings,
        title: "Terminal",
        icon: Icon::Terminal,
    },
    Page {
        id: PageId::Audio,
        group: Group::Settings,
        title: "Audio & Camera",
        icon: Icon::Audio,
    },
    Page {
        id: PageId::Recording,
        group: Group::Settings,
        title: "Recording",
        icon: Icon::Recording,
    },
    Page {
        id: PageId::Power,
        group: Group::Settings,
        title: "Power",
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
        let title = page(id).title;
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
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(size::PANEL_HEADER)
                    .px(space::S5)
                    .border_b_1()
                    .border_color(colors.line)
                    .text_size(text::PAGE)
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.page.title),
            )
            .child(
                div()
                    .p(space::S5)
                    .text_size(text::BODY)
                    .text_color(colors.text_muted)
                    .child("This page is not built in the GPUI workbench yet."),
            )
    }
}
