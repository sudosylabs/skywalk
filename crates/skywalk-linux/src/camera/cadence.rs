// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Some cameras accept a fixed interval but let automatic exposure lengthen
//! it. Only ask for fixed cadence after observing slow device timestamps.
//! The guard borrows the streaming device and restores the original value
//! before another capture can claim its buffers.

use std::io;

use v4l::control::{Control, Value};
use v4l::v4l_sys::{
    v4l2_exposure_auto_type_V4L2_EXPOSURE_APERTURE_PRIORITY as APERTURE,
    v4l2_exposure_auto_type_V4L2_EXPOSURE_AUTO as AUTO, V4L2_CID_EXPOSURE_AUTO as EXPOSURE,
    V4L2_CID_EXPOSURE_AUTO_PRIORITY as VARIABLE,
};
use v4l::Device;

pub(super) trait Controls {
    fn read(&self, id: u32) -> io::Result<Value>;
    fn variable(&self, enabled: bool) -> io::Result<()>;
}

impl Controls for Device {
    fn read(&self, id: u32) -> io::Result<Value> {
        self.control(id).map(|control| control.value)
    }

    fn variable(&self, enabled: bool) -> io::Result<()> {
        self.set_control(Control {
            id: VARIABLE,
            value: Value::Boolean(enabled),
        })
    }
}

enum State {
    Watching,
    Unchanged,
    Restore,
}

pub(super) struct Cadence<'a, C: Controls> {
    device: &'a C,
    limit_us: u64,
    previous: Option<(u32, u64)>,
    slow: u8,
    state: State,
}

impl<'a, C: Controls> Cadence<'a, C> {
    pub(super) fn new(device: &'a C, fps: u16) -> Self {
        Self {
            device,
            // Allow 25% timing variation, including USB scheduling jitter.
            limit_us: 1_250_000 / u64::from(fps.max(1)),
            previous: None,
            slow: 0,
            state: State::Watching,
        }
    }

    pub(super) fn observe(&mut self, sequence: u32, stamp_us: u64) {
        if !matches!(self.state, State::Watching) {
            return;
        }
        let Some((last, at)) = self.previous.replace((sequence, stamp_us)) else {
            return;
        };
        // A missing buffer or slow consumer does not establish that the
        // sensor is running slowly. Require consecutive camera intervals.
        if sequence != last.wrapping_add(1) || stamp_us.saturating_sub(at) <= self.limit_us {
            self.slow = 0;
            return;
        }
        self.slow += 1;
        if self.slow < 3 {
            return;
        }
        self.state = State::Unchanged;
        let Ok(Value::Integer(mode)) = self.device.read(EXPOSURE) else {
            return;
        };
        if (mode == i64::from(AUTO) || mode == i64::from(APERTURE))
            && matches!(self.device.read(VARIABLE), Ok(Value::Boolean(true)))
        {
            match self.device.variable(false) {
                Ok(()) => {
                    self.state = State::Restore;
                    tracing::debug!(target: skywalk::trace::CAMERA, "requested a fixed camera interval");
                }
                Err(error) => {
                    tracing::debug!(target: skywalk::trace::CAMERA, %error, "camera kept variable frame intervals")
                }
            }
        }
    }
}

impl<C: Controls> Drop for Cadence<'_, C> {
    fn drop(&mut self) {
        if matches!(self.state, State::Restore)
            && !matches!(self.device.read(VARIABLE), Ok(Value::Boolean(true)))
        {
            if let Err(error) = self.device.variable(true) {
                tracing::warn!(target: skywalk::trace::CAMERA, %error, "could not restore variable camera intervals");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    struct Camera {
        mode: Option<u32>,
        variable: Cell<bool>,
        refuse: bool,
        writes: RefCell<Vec<bool>>,
    }

    impl Camera {
        fn automatic() -> Self {
            Self {
                mode: Some(APERTURE),
                variable: Cell::new(true),
                refuse: false,
                writes: RefCell::default(),
            }
        }
    }

    impl Controls for Camera {
        fn read(&self, id: u32) -> io::Result<Value> {
            match id {
                EXPOSURE => self
                    .mode
                    .map(|mode| Value::Integer(mode.into()))
                    .ok_or(io::ErrorKind::Unsupported.into()),
                VARIABLE => Ok(Value::Boolean(self.variable.get())),
                _ => unreachable!(),
            }
        }

        fn variable(&self, enabled: bool) -> io::Result<()> {
            self.writes.borrow_mut().push(enabled);
            if self.refuse {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            self.variable.set(enabled);
            Ok(())
        }
    }

    fn slow(cadence: &mut Cadence<Camera>) {
        for sequence in 0..10 {
            cadence.observe(sequence, u64::from(sequence) * 100_000);
        }
    }

    #[test]
    fn slow_automatic_exposure_is_constrained_for_the_stream_only() {
        for mode in [AUTO, APERTURE] {
            let camera = Camera {
                mode: Some(mode),
                ..Camera::automatic()
            };
            let mut cadence = Cadence::new(&camera, 30);
            slow(&mut cadence);
            assert!(!camera.variable.get());
            drop(cadence);
            assert_eq!(*camera.writes.borrow(), [false, true]);
        }
    }

    #[test]
    fn gaps_and_isolated_delays_do_not_change_the_camera() {
        let camera = Camera::automatic();
        let mut cadence = Cadence::new(&camera, 30);
        for (sequence, stamp) in [
            (0, 0),
            (1, 48),
            (2, 96),
            (4, 192),
            (5, 240),
            (6, 288),
            (7, 321),
            (8, 354),
            (9, 387),
        ] {
            cadence.observe(sequence, stamp * 1000);
        }
        slow(&mut Cadence::new(&camera, 10));
        assert!(camera.writes.borrow().is_empty());
    }

    #[test]
    fn unsupported_manual_and_fixed_cameras_are_left_alone() {
        for (mode, enabled) in [(None, true), (Some(1), true), (Some(AUTO), false)] {
            let camera = Camera {
                mode,
                variable: Cell::new(enabled),
                ..Camera::automatic()
            };
            slow(&mut Cadence::new(&camera, 30));
            assert!(camera.writes.borrow().is_empty());
        }
    }

    #[test]
    fn failed_write_is_neither_retried_nor_undone() {
        let camera = Camera {
            refuse: true,
            ..Camera::automatic()
        };
        slow(&mut Cadence::new(&camera, 30));
        assert_eq!(*camera.writes.borrow(), [false]);
    }
}
