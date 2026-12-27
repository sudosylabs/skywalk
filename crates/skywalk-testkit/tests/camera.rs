// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The Camera service alone: a host's camera viewed from the controller.

#[path = "camera/ending.rs"]
mod ending;
#[path = "camera/opening.rs"]
mod opening;
#[path = "camera/startup.rs"]
mod startup;

use expect_test::expect;
use std::time::Duration;

use skywalk::camera::CameraConfig;
use skywalk::{Error, ServiceKind};
use skywalk_testkit::camera::{config, CameraHost};
use skywalk_testkit::desktop::{delta, keyframe};
use skywalk_testkit::{traced, TestResult};

/// A camera opens once per owner at the size asked, pictures start at the
/// first keyframe, a large one arrives whole, and the opening is recorded
/// with the size the camera opened at.
#[test]
fn pictures_start_at_a_keyframe_and_arrive_whole() -> TestResult {
    let trace = traced();
    let host = CameraHost::start()?;
    let controller = &host.pair.controller.core;
    let owner = host.pair.attach(&host.connection, ServiceKind::Camera);
    let camera = controller.open_camera_service(owner.id, owner.generation, config())?;
    assert!(
        matches!(
            controller.open_camera_service(owner.id, owner.generation, config()),
            Err(Error::Busy)
        ),
        "an owner opens its camera once"
    );
    assert_eq!(
        camera.config(),
        config(),
        "the camera opens at the size asked"
    );
    let source = host.cameras.latest();
    assert_eq!(
        source.start(),
        skywalk::camera::CameraStart::Standard,
        "preserve the direct camera startup"
    );
    let events = source.trace_camera().expect("first trace");
    let feedback = camera.trace_feedback().expect("first viewer trace");
    assert!(camera.trace_feedback().is_none(), "one observer per viewer");
    assert!(source.trace_camera().is_none(), "one observer per capture");
    assert!(
        source.take_keyframe_request(),
        "a new viewer asks for a keyframe"
    );
    source.publish(delta(1, vec![1; 5]))?;
    assert!(
        camera.recv_timeout(Duration::from_millis(100)).is_none(),
        "a delta before the keyframe was shown"
    );
    let large = keyframe(2, vec![7; 1024 * 1024]);
    source.publish(large.clone())?;
    assert_eq!(
        camera.recv_timeout(Duration::from_secs(5)),
        Some(large),
        "a large keyframe arrives whole"
    );
    let ack = feedback.recv_timeout(Duration::from_secs(5))?;
    assert_eq!(
        ack.sequence, 0,
        "the first transmitted picture was acknowledged"
    );
    assert!(
        ack.received <= ack.writing && ack.writing <= ack.submitted,
        "the viewer records receipt before submitting feedback"
    );
    assert_eq!(
        camera.missed_feedback(),
        0,
        "the acknowledgement was traced"
    );
    use skywalk::camera::CameraEvent;
    let next = || {
        events
            .recv_timeout(Duration::from_secs(5))
            .map(|(_, event)| event)
    };
    assert!(
        matches!(
            next()?,
            CameraEvent::Published {
                stamp: 1,
                waiting: true,
                ..
            }
        ),
        "pre-keyframe suppression is visible"
    );
    assert!(
        matches!(
            next()?,
            CameraEvent::Published {
                stamp: 2,
                waiting: false,
                ..
            }
        ),
        "track the admitted frame"
    );
    assert!(
        matches!(
            next()?,
            CameraEvent::Writing {
                stamp: 2,
                sequence: 0,
                ..
            }
        ),
        "associate the publication with its wire sequence"
    );
    assert!(
        matches!(next()?, CameraEvent::Written { sequence: 0 }),
        "finish the write"
    );
    assert!(
        matches!(
            next()?,
            CameraEvent::Feedback {
                sequence: 0,
                outstanding: 0
            }
        ),
        "observe feedback without polling the path"
    );
    let counts = source.camera_counts();
    assert_eq!(counts.offered, 1, "only the keyframe reached the queue");
    assert_eq!(counts.missed_events, 0, "complete trace");
    skywalk_testkit::assert_story(
        expect![[r#"
        host:
          camera: camera opened fps=30 height=480 service=1 width=640
    "#]],
        || trace.story(&["camera"]),
    );
    Ok(())
}

/// A camera asked for at a size it cannot have, or one the host does not
/// have, is refused, nothing starts, and the connection stays.
#[test]
fn an_unknown_camera_or_an_invalid_size_is_refused_and_nothing_starts() -> TestResult {
    let trace = traced();
    let host = CameraHost::start()?;
    let controller = &host.pair.controller.core;
    let owner = host.pair.attach(&host.connection, ServiceKind::Camera);
    assert!(
        matches!(
            controller.open_camera_service(
                owner.id,
                owner.generation,
                CameraConfig { fps: 0, ..config() }
            ),
            Err(Error::InvalidSetting(_))
        ),
        "a camera at no frame rate is refused as an invalid setting"
    );
    assert!(
        matches!(
            controller.open_camera_service(
                owner.id,
                owner.generation,
                CameraConfig {
                    device_id: "no-such-camera".into(),
                    ..config()
                }
            ),
            Err(Error::Unsupported(_))
        ),
        "a camera the host does not have is refused as unsupported"
    );
    assert!(
        host.cameras.opened() == 0,
        "a refused camera starts no capture"
    );
    assert!(
        host.connection_active(),
        "a refused camera keeps the connection"
    );
    trace.wait_for_records("camera not opened", 1);
    skywalk_testkit::assert_story(
        expect![[r#"
        host:
          camera: camera not opened error=unsupported reason=camera device service=1
          camera: camera stream ended ended=unsupported service=1
    "#]],
        || trace.story(&["camera"]),
    );
    Ok(())
}
