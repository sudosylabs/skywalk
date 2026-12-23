// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Skywalk's GPUI workbench: one window whose titlebar holds the open tabs, with Home first.
//!
//! The parts, from the outside in:
//! - [`platform`] says what differs between macOS, Windows and Linux.
//! - [`settings`] owns every setting's value and saves changes to settings.json.
//! - [`theme`] holds the design tokens every view draws with; [`icons`] the line icons.
//! - [`ui`] holds the controls (buttons, switches, segmented controls) built on gpui-base's
//!   behaviour with the tokens' look.
//! - [`engine`] opens this computer's installation and publishes what the views show of it;
//!   [`computers`] is how they show the paired computers, and [`pairing`] walks a person
//!   through pairing another.
//! - [`permissions`] follows what this computer's system lets Skywalk do, and tells the
//!   engine; on macOS, [`hosting`] keeps the main display hosted for paired computers.
//! - [`connection`] is the step a computer's desktop and its files both start with: connect,
//!   then wait for the other computer to let this one in.
//! - [`desktop`] connects a computer's tab to its desktop and turns this computer's input
//!   into the other's; [`files`] opens a computer's Files service and follows its transfers.
//! - [`terminal`] reads a computer's shell into the grid its terminal tab draws, and turns
//!   keys into what the shell reads; [`camera`] opens a computer's camera, and saves its
//!   pictures and recordings.
//! - [`diagnostics`] exports what explains a session, and shows where the logs are.
//! - [`tray`] keeps the tray (menu bar) icon: its state, its menu and the way back to a
//!   closed window. On Windows and Linux, `instance` hands a second launch to the first.
//! - [`workbench`] owns the window: its titlebar, the tab service and the open tabs; a
//!   computer's tab ([`workbench::remote`]) draws its desktop, and its Files tab
//!   ([`workbench::files`]) both computers' folders and the transfers between them; its
//!   Terminal and Camera tabs ([`workbench::terminal`], [`workbench::camera`]) its shell and
//!   its camera.
//! - [`home`] is the permanent first tab: a sidebar of pages, Devices first.

// GPUI's test macro names the crate `gpui`.
#[cfg(test)]
extern crate gpui_kit as gpui;

pub mod app;
pub mod camera;
pub mod computers;
pub mod connection;
pub mod desktop;
pub mod diagnostics;
pub mod engine;
pub mod files;
pub mod home;
pub mod hosting;
pub mod icons;
#[cfg(not(target_os = "macos"))]
pub mod instance;
pub mod language;
pub mod pairing;
pub mod permissions;
pub mod platform;
pub mod screenshots;
pub mod settings;
pub mod sign_in;
pub mod telemetry;
pub mod terminal;
pub mod theme;
pub mod tray;
pub mod ui;
pub mod workbench;
