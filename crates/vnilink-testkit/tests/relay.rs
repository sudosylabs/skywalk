// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Relayed connections alone: two engines with no direct route, so all
//! they exchange crosses a relay on this computer.

use expect_test::expect;

use vnilink_testkit::files::{check, Moving, Way};
use vnilink_testkit::relay::LocalRelay;
use vnilink_testkit::{traced, Pair, TestResult, FILES};

/// A connection between engines without a direct route goes through the
/// relay, says so in its paths, and the binding is recorded.
#[test]
fn a_connection_without_a_direct_route_goes_through_the_relay() -> TestResult {
    let trace = traced();
    let relay = LocalRelay::start();
    let (host, controller) = FILES;
    let pair = Pair::relayed(relay.url(), host, controller);
    let session = pair.controller.connect_services(&pair.host)?;
    let paths = pair.controller.core.controller_session_paths(session.id)?;
    assert!(!paths.is_empty(), "a live connection has a path");
    assert!(
        paths.iter().all(|path| path.relay),
        "without a direct route every path crosses the relay: {paths:?}"
    );
    assert!(relay.carried() > 0, "the relay carries the connection");
    vnilink_testkit::assert_story(
        expect![[r#"
        controller:
          relay: endpoint bound listen=RelayOnly relay=true
        host:
          relay: endpoint bound listen=RelayOnly relay=true
    "#]],
        || trace.story(&["relay"]),
    );
    Ok(())
}

/// A folder uploaded across the relay arrives byte for byte, both sides
/// completing it.
#[test]
fn files_cross_the_relay_exactly() -> TestResult {
    let trace = traced();
    let relay = LocalRelay::start();
    let (host, controller) = FILES;
    let pair = Pair::relayed(relay.url(), host, controller);
    std::fs::create_dir_all(pair.host.folder().join("inbox"))?;
    check(
        &trace,
        &pair,
        Moving {
            way: Way::Upload,
            files: &[("a.txt", 1024), ("b/c.bin", 3 * 1024 * 1024 + 11)],
            folders: &[],
            from: "set",
            to: "inbox",
            drivers: true,
        },
        expect![[r#"
            controller:
              files: job state from=preparing job=1 sender=true to=serving
              files: file served ended=sent from=0 sent=1024 size=1024
              files: file served ended=sent from=0 sent=3145739 size=3145739
              files: job state done_bytes=3146763 files_done=2 from=serving job=1 sender=true to=complete
            host:
              files: file received outcome=received resumed_at=0 size=1024 took=1024
              files: file received outcome=received resumed_at=0 size=3145739 took=3145739
              files: received files flushed job=1
              files: job state done_bytes=3146763 files_done=2 from=transferring job=1 sender=false to=complete
        "#]],
    )?;
    assert!(relay.carried() > 0, "the files crossed the relay");
    Ok(())
}

#[test]
fn the_host_selects_a_conservative_camera_start_only_when_audio_shares_the_relay() -> TestResult {
    let trace = traced();
    use std::sync::Arc;
    use vnilink::audio::AudioKind;
    use vnilink::camera::CameraStart;
    use vnilink::ServiceKind;
    use vnilink_testkit::{audio, camera, desktop::keyframe, wait_for, DEFAULT_WAIT};

    let relay = LocalRelay::start();
    let pair = Pair::relayed(relay.url(), Default::default(), Default::default());
    let cameras = Arc::new(camera::StandInCameras::default());
    pair.host.core.set_camera_factory(Some(cameras.clone()))?;
    pair.host
        .core
        .set_audio_factory(Some(Arc::new(audio::StandInAudio::default())))?;
    for kind in [ServiceKind::Camera, ServiceKind::SystemAudio] {
        pair.host.core.set_service_sharing(kind, true)?;
    }
    let connection = pair.controller.connect_services(&pair.host)?;
    let first = pair.controller.open_camera(&connection, camera::config())?;
    let initial = cameras.latest();
    assert_eq!(
        initial.start(),
        CameraStart::Standard,
        "a camera alone uses its normal rate"
    );
    first.close();
    wait_for("the first camera to close", DEFAULT_WAIT, || {
        (initial.is_cancelled() && pair.host.core.hosted_services().ok()?.is_empty()).then_some(())
    });
    let owner = pair.attach(&connection, ServiceKind::SystemAudio);
    let sound = pair.controller.core.open_audio_service(
        owner.id,
        owner.generation,
        audio::config(AudioKind::System),
    )?;
    let second = pair.controller.open_camera(&connection, camera::config())?;
    let source = cameras.latest();
    assert_eq!(
        source.start(),
        CameraStart::SharedRelay,
        "audio is already active on this relay"
    );
    let picture = keyframe(42, vec![7; 32 * 1024]);
    source.publish(picture.clone())?;
    assert_eq!(
        second.recv_timeout(DEFAULT_WAIT),
        Some(picture),
        "deliver the opening keyframe intact"
    );
    let opening = wait_for("the host to receive opening feedback", DEFAULT_WAIT, || {
        source.opening_delivery()
    });
    assert_eq!(
        opening.bytes,
        32 * 1024,
        "measure only the acknowledged payload"
    );
    assert!(
        initial.opening_delivery().is_none(),
        "feedback belongs to this stream only"
    );
    vnilink_testkit::assert_story(
        expect![[r#"
        controller:
          relay: endpoint bound listen=RelayOnly relay=true
        host:
          relay: endpoint bound listen=RelayOnly relay=true
    "#]],
        || trace.story(&["relay"]),
    );
    second.close();
    sound.close();
    Ok(())
}
