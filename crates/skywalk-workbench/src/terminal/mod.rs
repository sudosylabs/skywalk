// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! A shell on another computer, for a terminal tab.
//!
//! [`TerminalSession`] opens the shell and follows it; [`screen`] reads the shell's output
//! into the grid the tab draws; [`keys`] turns this computer's keys and pastes into what the
//! shell reads.

pub mod keys;
pub mod screen;
mod session;

pub use session::{Phase, TerminalSession};
