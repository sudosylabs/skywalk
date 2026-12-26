// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Application adapter value types. Every type is records, enums, strings,
//! numbers, bytes, options, and vectors only.

use crate::error::{map_error, FfiError};

/// Directional grants. Pairing alone sets none of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct FfiGrants {
    pub view: bool,
    pub control: bool,
    pub clipboard: bool,
    pub transfer: bool,
}

/// What this installation can do today. Audio stays false.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct FfiCapabilities {
    pub desktop_capture: bool,
    pub keyboard: bool,
    pub pointer: bool,
    pub clipboard: bool,
    pub file_transfer: bool,
    pub audio: bool,
    pub monitors: u8,
    pub h264_encode: bool,
    pub h264_decode: bool,
}

/// Probe-validated video abilities. Every set bit means a backend
/// initialized and processed a sample.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FfiCodecSupport {
    pub codec: FfiVideoCodec,
    pub encode: bool,
    pub decode: bool,
    pub hardware: bool,
}
impl From<skywalk::CodecSupport> for FfiCodecSupport {
    fn from(value: skywalk::CodecSupport) -> Self {
        Self {
            codec: value.codec.into(),
            encode: value.encode,
            decode: value.decode,
            hardware: value.hardware,
        }
    }
}
impl From<FfiCodecSupport> for skywalk::CodecSupport {
    fn from(value: FfiCodecSupport) -> Self {
        Self {
            codec: value.codec.into(),
            encode: value.encode,
            decode: value.decode,
            hardware: value.hardware,
        }
    }
}
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FfiVideoCodecCaps {
    #[serde(default)]
    pub additional: Vec<FfiCodecSupport>,
    pub encode_baseline: bool,
    pub encode_high: bool,
    pub decode_baseline: bool,
    pub decode_high: bool,
    pub max_width: u16,
    pub max_height: u16,
    pub hardware: bool,
    pub device: String,
    pub chroma444: bool,
}
impl From<skywalk::VideoCodecCaps> for FfiVideoCodecCaps {
    fn from(value: skywalk::VideoCodecCaps) -> Self {
        Self {
            additional: value.additional.into_iter().map(Into::into).collect(),
            encode_baseline: value.encode_baseline,
            encode_high: value.encode_high,
            decode_baseline: value.decode_baseline,
            decode_high: value.decode_high,
            max_width: value.max_width,
            max_height: value.max_height,
            hardware: value.hardware,
            device: value.device,
            chroma444: value.chroma444,
        }
    }
}
impl From<FfiVideoCodecCaps> for skywalk::VideoCodecCaps {
    fn from(value: FfiVideoCodecCaps) -> Self {
        Self {
            additional: value.additional.into_iter().map(Into::into).collect(),
            encode_baseline: value.encode_baseline,
            encode_high: value.encode_high,
            decode_baseline: value.decode_baseline,
            decode_high: value.decode_high,
            max_width: value.max_width,
            max_height: value.max_height,
            hardware: value.hardware,
            device: value.device,
            chroma444: value.chroma444,
        }
    }
}

/// Preferred limits for the platform encoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct FfiQuality {
    pub max_bitrate_kbps: u32,
    pub max_frame_rate: u8,
    pub max_width: u16,
    pub max_height: u16,
}
impl From<skywalk::Quality> for FfiQuality {
    fn from(value: skywalk::Quality) -> Self {
        Self {
            max_bitrate_kbps: value.max_bitrate_kbps,
            max_frame_rate: value.max_frame_rate,
            max_width: value.max_width,
            max_height: value.max_height,
        }
    }
}

pub fn new_quality(
    max_bitrate_kbps: u32,
    max_frame_rate: u8,
    max_width: u16,
    max_height: u16,
) -> Result<FfiQuality, FfiError> {
    skywalk::Quality::new(max_bitrate_kbps, max_frame_rate, max_width, max_height)
        .map(|quality| FfiQuality {
            max_bitrate_kbps: quality.max_bitrate_kbps,
            max_frame_rate: quality.max_frame_rate,
            max_width: quality.max_width,
            max_height: quality.max_height,
        })
        .map_err(map_error)
}

/// Which side of a session this installation is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum FfiSessionRole {
    Controller,
    Host,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub enum FfiSessionPhase {
    Connecting,
    Authenticated,
    Authorized,
    Negotiating,
    Active,
    Reconnecting,
    Stopping,
    Closed,
    Failed { message: String },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FfiSessionInfo {
    #[serde(serialize_with = "crate::types::serialize_u64")]
    pub id: u64,
    #[serde(serialize_with = "crate::types::serialize_u64")]
    pub generation: u64,
    pub role: FfiSessionRole,
    pub phase: FfiSessionPhase,
    pub peer_id: String,
}

/// One capability a paired computer reported, by stable name and coarse status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfiCapabilityStatus {
    pub capability: String,
    pub status: String,
}

pub(crate) fn capability_name(capability: skywalk::Capability) -> &'static str {
    match capability {
        skywalk::Capability::DesktopView => "desktopView",
        skywalk::Capability::DesktopControl => "desktopControl",
        skywalk::Capability::Clipboard => "clipboard",
        skywalk::Capability::Files => "files",
        skywalk::Capability::Terminal => "terminal",
        skywalk::Capability::Camera => "camera",
        skywalk::Capability::SystemAudio => "systemAudio",
        skywalk::Capability::Microphone => "microphone",
        skywalk::Capability::SystemLock => "systemLock",
        skywalk::Capability::SystemRestart => "systemRestart",
        skywalk::Capability::SystemShutdown => "systemShutdown",
        skywalk::Capability::SystemPrivacy => "systemPrivacy",
        skywalk::Capability::Recording => "recording",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FfiDeviceInfo {
    pub os: Option<String>,
    pub presence: String,
    pub endpoint_id: String,
    pub hostname: Option<String>,
    pub pet_name: Option<String>,
    pub relays: Vec<String>,
    pub direct: Vec<String>,
    pub grants: FfiGrants,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FfiSnapshot {
    pub endpoint_id: String,
    pub public_relay: bool,
    pub relay_urls: Vec<String>,
    pub hosting: bool,
    pub devices: Vec<FfiDeviceInfo>,
    pub incoming: Option<FfiSessionInfo>,
    pub outgoing: Option<FfiSessionInfo>,
    pub capabilities: FfiCapabilities,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FfiPairingFile {
    pub bytes: Vec<u8>,
    pub check: String,
    #[serde(serialize_with = "crate::types::serialize_u64")]
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FfiPairingPreview {
    /// Opaque handle for `confirm_pairing`. The invitation token never
    /// crosses the FFI.
    #[serde(serialize_with = "crate::types::serialize_u64")]
    pub id: u64,
    pub endpoint_id: String,
    pub check: String,
    #[serde(serialize_with = "crate::types::serialize_u64")]
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FfiControlRequest {
    pub endpoint_id: String,
    pub tries_left: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfiSessionPath {
    pub relay: bool,
    pub selected: bool,
    pub rtt_ms: u64,
    pub tx_bytes: u64,
    pub rx_bytes: u64,
}

/// One encoded video frame. Screen content: never logged.
///
/// `display_id`/`revision` attest the captured source (topology display id
/// and revision); zero means unstamped. Viewers map pointer input by this
/// id instead of guessing from picture dimensions.
#[derive(Clone, PartialEq, Eq)]
pub struct FfiEncodedFrame {
    pub codec: FfiVideoCodec,
    pub keyframe: bool,
    pub timestamp_us: u64,
    pub payload: Vec<u8>,
    pub display_id: u64,
    pub revision: u64,
    pub role: FfiFrameRole,
    /// Where the picture changed since the one before it; see
    /// [`skywalk::EncodedFrame::regions`].
    pub regions: Option<Vec<FfiRegion>>,
    pub timing: FfiFrameTiming,
}

/// A part of a picture, in its pixels; see [`skywalk::Region`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FfiRegion {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

impl From<skywalk::Region> for FfiRegion {
    fn from(value: skywalk::Region) -> Self {
        Self {
            x: value.x,
            y: value.y,
            width: value.width,
            height: value.height,
        }
    }
}

impl From<FfiRegion> for skywalk::Region {
    fn from(value: FfiRegion) -> Self {
        Self {
            x: value.x,
            y: value.y,
            width: value.width,
            height: value.height,
        }
    }
}

/// What a frame is to the picture; see [`skywalk::FrameRole`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FfiFrameRole {
    #[default]
    Changed,
    Unchanged,
    Still,
}

impl FfiFrameRole {
    pub fn label(self) -> &'static str {
        match self {
            Self::Changed => "changed",
            Self::Unchanged => "unchanged",
            Self::Still => "still",
        }
    }
}

impl From<skywalk::FrameRole> for FfiFrameRole {
    fn from(value: skywalk::FrameRole) -> Self {
        match value {
            skywalk::FrameRole::Changed => Self::Changed,
            skywalk::FrameRole::Unchanged => Self::Unchanged,
            skywalk::FrameRole::Still => Self::Still,
        }
    }
}

/// Where a received frame's time went; see [`skywalk::FrameTiming`].
/// Telemetry, not content: it never makes two frames unequal.
#[derive(Clone, Copy, Debug, Default)]
pub struct FfiFrameTiming {
    /// Capture to send on the host, in microseconds.
    pub host_us: u32,
    /// Time queued on this computer before it was read, in microseconds.
    pub queued_us: u32,
}

impl PartialEq for FfiFrameTiming {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for FfiFrameTiming {}

impl FfiEncodedFrame {
    pub fn new(
        codec: FfiVideoCodec,
        keyframe: bool,
        timestamp_us: u64,
        payload: Vec<u8>,
    ) -> Result<Self, FfiError> {
        skywalk::EncodedFrame::new(codec.into(), keyframe, timestamp_us, payload)
            .map(Into::into)
            .map_err(map_error)
    }
    pub fn h264(keyframe: bool, timestamp_us: u64, payload: Vec<u8>) -> Result<Self, FfiError> {
        Self::new(FfiVideoCodec::H264, keyframe, timestamp_us, payload)
    }
    pub fn with_source(mut self, display_id: u64, revision: u64) -> Self {
        self.display_id = display_id;
        self.revision = revision;
        self
    }
    pub(crate) fn into_core(self) -> Result<skywalk::EncodedFrame, FfiError> {
        let frame = match self.role {
            FfiFrameRole::Still => skywalk::EncodedFrame::still(self.timestamp_us, self.payload),
            FfiFrameRole::Changed | FfiFrameRole::Unchanged => skywalk::EncodedFrame::new(
                self.codec.into(),
                self.keyframe,
                self.timestamp_us,
                self.payload,
            )
            .map(|frame| match self.role {
                FfiFrameRole::Unchanged => frame.unchanged(),
                _ => frame,
            }),
        };
        frame
            .map(|frame| {
                frame
                    .with_source(self.display_id, self.revision)
                    .with_regions(
                        self.regions
                            .map(|regions| regions.into_iter().map(Into::into).collect()),
                    )
            })
            .map_err(map_error)
    }
}
impl From<skywalk::EncodedFrame> for FfiEncodedFrame {
    fn from(value: skywalk::EncodedFrame) -> Self {
        Self {
            codec: value.codec.into(),
            keyframe: value.keyframe,
            timestamp_us: value.timestamp_us,
            payload: value.payload,
            display_id: value.display_id,
            revision: value.revision,
            role: value.role.into(),
            regions: value
                .regions
                .map(|regions| regions.into_iter().map(Into::into).collect()),
            timing: FfiFrameTiming {
                host_us: value.timing.host_us,
                queued_us: value.timing.queued_us,
            },
        }
    }
}
impl std::fmt::Debug for FfiEncodedFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FfiEncodedFrame")
            .field("codec", &self.codec)
            .field("keyframe", &self.keyframe)
            .field("timestamp_us", &self.timestamp_us)
            .field("display_id", &self.display_id)
            .field("revision", &self.revision)
            .field("role", &self.role)
            .field("regions", &self.regions.as_ref().map(Vec::len))
            .field("payload_len", &self.payload.len())
            .finish()
    }
}

/// A codec the app's window decodes, whether in hardware, whether at
/// 4:4:4, and whether it shows only BT.601 pictures right; see
/// [`skywalk::WindowDecoder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FfiWindowDecoder {
    pub codec: FfiVideoCodec,
    pub hardware: bool,
    pub chroma444: bool,
    pub bt601: bool,
}

impl From<FfiWindowDecoder> for skywalk::WindowDecoder {
    fn from(value: FfiWindowDecoder) -> Self {
        Self {
            codec: value.codec.into(),
            hardware: value.hardware,
            chroma444: value.chroma444,
            bt601: value.bt601,
        }
    }
}

/// Stable application codec identity; domain negotiation owns preference order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum FfiVideoCodec {
    H264,
    H265,
    Vp8,
    Vp9,
    Av1,
}
impl From<skywalk::VideoCodec> for FfiVideoCodec {
    fn from(value: skywalk::VideoCodec) -> Self {
        match value {
            skywalk::VideoCodec::H264 => Self::H264,
            skywalk::VideoCodec::H265 => Self::H265,
            skywalk::VideoCodec::Vp8 => Self::Vp8,
            skywalk::VideoCodec::Vp9 => Self::Vp9,
            skywalk::VideoCodec::Av1 => Self::Av1,
        }
    }
}
impl From<FfiVideoCodec> for skywalk::VideoCodec {
    fn from(value: FfiVideoCodec) -> Self {
        match value {
            FfiVideoCodec::H264 => Self::H264,
            FfiVideoCodec::H265 => Self::H265,
            FfiVideoCodec::Vp8 => Self::Vp8,
            FfiVideoCodec::Vp9 => Self::Vp9,
            FfiVideoCodec::Av1 => Self::Av1,
        }
    }
}
impl FfiVideoCodec {
    pub fn label(self) -> &'static str {
        skywalk::VideoCodec::from(self).label()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FfiKeyboardMode {
    Character,
    Map,
    Translate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FfiPointerButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FfiEvent {
    HostingChanged {
        hosting: bool,
    },
    /// A folder watched with `watch_folder` changed.
    FolderChanged {
        watch: u64,
    },
    /// A paired computer asked this one to restart or shut down.
    SystemActionScheduled {
        operation_id: u64,
        action: crate::FfiSystemAction,
        endpoint_id: String,
        remaining_ms: u32,
    },
    SystemActionEnded {
        operation_id: u64,
        state: crate::FfiOperationState,
    },
    DevicePaired {
        endpoint_id: String,
    },
    DeviceAuthorized {
        endpoint_id: String,
    },
    DeviceRevoked {
        endpoint_id: String,
    },
    DeviceUnpaired {
        endpoint_id: String,
    },
    ControlRequested {
        endpoint_id: String,
    },
    ControlRequestEnded {
        endpoint_id: String,
    },
    ControlCheck {
        endpoint_id: String,
        check: String,
    },
    AdmissionRequested {
        request_id: u64,
        endpoint_id: String,
        remaining_ms: u64,
    },
    AdmissionRequestEnded {
        request_id: u64,
    },
    AdmissionWaiting {
        endpoint_id: String,
        waiting: bool,
    },
    AddressesUpdated {
        endpoint_id: String,
    },
    PeerRenamed {
        endpoint_id: String,
        hostname: Option<String>,
    },
    PresenceChanged {
        endpoint_id: String,
        presence: String,
    },
    RouteChanged {
        endpoint_id: String,
        route: Option<skywalk::Route>,
    },
    PeerAvailabilityChanged {
        endpoint_id: String,
    },
    SessionChanged {
        id: u64,
        generation: u64,
        role: FfiSessionRole,
        phase: FfiSessionPhase,
        peer_id: String,
    },
    ServiceChanged {
        service: crate::FfiServiceInfo,
    },
    HostedServiceChanged {
        service: crate::FfiServiceInfo,
    },
    InputFailed {
        id: u64,
        message: String,
    },
    DesktopClipboardReceived {
        service: crate::FfiServiceInfo,
    },
    TopologyChanged {
        revision: u64,
    },
    HostLocked {
        locked: bool,
    },
}

/// One display in a host snapshot. Origins are desktop pixels and may be negative.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FfiDisplay {
    pub id: u64,
    pub origin_x: i32,
    pub origin_y: i32,
    pub width: u16,
    pub height: u16,
    pub rotation_deg: u16,
    pub scale_percent: u16,
    pub revision: u64,
}

pub(crate) fn grants(grants: &skywalk::Grants) -> FfiGrants {
    FfiGrants {
        view: grants.view,
        control: grants.control,
        clipboard: grants.clipboard,
        transfer: grants.transfer,
    }
}

pub(crate) fn capabilities(capabilities: &skywalk::Capabilities) -> FfiCapabilities {
    FfiCapabilities {
        desktop_capture: capabilities.desktop_capture,
        keyboard: capabilities.keyboard,
        pointer: capabilities.pointer,
        clipboard: capabilities.clipboard,
        file_transfer: capabilities.file_transfer,
        audio: capabilities.audio,
        monitors: capabilities.monitors,
        h264_encode: capabilities.h264_encode,
        h264_decode: capabilities.h264_decode,
    }
}

pub(crate) fn quality_record(quality: &skywalk::Quality) -> FfiQuality {
    (*quality).into()
}

pub(crate) fn to_quality(quality: FfiQuality) -> Result<skywalk::Quality, FfiError> {
    skywalk::Quality::new(
        quality.max_bitrate_kbps,
        quality.max_frame_rate,
        quality.max_width,
        quality.max_height,
    )
    .map_err(map_error)
}

pub(crate) fn session_role(role: skywalk::SessionRole) -> FfiSessionRole {
    match role {
        skywalk::SessionRole::Controller => FfiSessionRole::Controller,
        skywalk::SessionRole::Host => FfiSessionRole::Host,
    }
}

pub(crate) fn session_phase(phase: &skywalk::SessionPhase) -> FfiSessionPhase {
    match phase {
        skywalk::SessionPhase::Connecting => FfiSessionPhase::Connecting,
        skywalk::SessionPhase::Authenticated => FfiSessionPhase::Authenticated,
        skywalk::SessionPhase::Authorized => FfiSessionPhase::Authorized,
        skywalk::SessionPhase::Negotiating => FfiSessionPhase::Negotiating,
        skywalk::SessionPhase::Active => FfiSessionPhase::Active,
        skywalk::SessionPhase::Reconnecting => FfiSessionPhase::Reconnecting,
        skywalk::SessionPhase::Stopping => FfiSessionPhase::Stopping,
        skywalk::SessionPhase::Closed => FfiSessionPhase::Closed,
        skywalk::SessionPhase::Failed(message) => FfiSessionPhase::Failed {
            message: message.clone(),
        },
    }
}

pub(crate) fn session_info(info: skywalk::SessionInfo) -> FfiSessionInfo {
    FfiSessionInfo {
        id: info.id,
        generation: info.generation,
        role: session_role(info.role),
        phase: session_phase(&info.phase),
        peer_id: info.peer_id,
    }
}

pub(crate) fn device_info(info: skywalk::DeviceInfo) -> FfiDeviceInfo {
    FfiDeviceInfo {
        os: info.os.map(|os| {
            match os {
                skywalk::OperatingSystem::Macos => "macos",
                skywalk::OperatingSystem::Windows => "windows",
                skywalk::OperatingSystem::Linux => "linux",
                skywalk::OperatingSystem::Other => "other",
            }
            .to_string()
        }),
        presence: presence_label(info.presence).to_string(),
        endpoint_id: info.endpoint_id,
        hostname: info.hostname,
        pet_name: info.pet_name,
        relays: info.relays,
        direct: info.direct.iter().map(|addr| addr.to_string()).collect(),
        grants: grants(&info.grants),
    }
}

pub(crate) fn snapshot(snapshot: skywalk::Snapshot) -> FfiSnapshot {
    FfiSnapshot {
        endpoint_id: snapshot.endpoint_id,
        public_relay: snapshot.public_relay,
        relay_urls: snapshot.relay_urls,
        hosting: snapshot.hosting,
        devices: snapshot.devices.into_iter().map(device_info).collect(),
        incoming: snapshot.incoming.map(session_info),
        outgoing: snapshot.outgoing.map(session_info),
        capabilities: capabilities(&snapshot.capabilities),
    }
}

pub(crate) fn pairing_file(file: skywalk::PairingFile) -> FfiPairingFile {
    FfiPairingFile {
        bytes: file.bytes,
        check: file.check,
        expires_at_ms: file.expires_at_ms,
    }
}

pub(crate) fn pairing_preview(id: u64, preview: &skywalk::PairingPreview) -> FfiPairingPreview {
    FfiPairingPreview {
        id,
        endpoint_id: preview.endpoint_id.clone(),
        check: preview.check.clone(),
        expires_at_ms: preview.expires_at_ms,
    }
}

pub(crate) fn control_request(request: skywalk::ControlRequest) -> FfiControlRequest {
    FfiControlRequest {
        endpoint_id: request.endpoint_id,
        tries_left: request.tries_left,
    }
}

pub(crate) fn session_path(path: &skywalk::SessionPath) -> FfiSessionPath {
    FfiSessionPath {
        relay: path.relay,
        selected: path.selected,
        rtt_ms: path.rtt_ms,
        tx_bytes: path.tx_bytes,
        rx_bytes: path.rx_bytes,
    }
}

pub(crate) fn keyboard_mode(mode: skywalk::KeyboardMode) -> FfiKeyboardMode {
    match mode {
        skywalk::KeyboardMode::Character => FfiKeyboardMode::Character,
        skywalk::KeyboardMode::Map => FfiKeyboardMode::Map,
        skywalk::KeyboardMode::Translate => FfiKeyboardMode::Translate,
    }
}

pub(crate) fn to_keyboard_mode(mode: FfiKeyboardMode) -> skywalk::KeyboardMode {
    match mode {
        FfiKeyboardMode::Character => skywalk::KeyboardMode::Character,
        FfiKeyboardMode::Map => skywalk::KeyboardMode::Map,
        FfiKeyboardMode::Translate => skywalk::KeyboardMode::Translate,
    }
}

pub(crate) fn presence_label(presence: skywalk::DevicePresence) -> &'static str {
    match presence {
        skywalk::DevicePresence::Connected => "connected",
        skywalk::DevicePresence::Connecting => "connecting",
        skywalk::DevicePresence::Reconnecting => "reconnecting",
        skywalk::DevicePresence::NotAccepting => "notAccepting",
        skywalk::DevicePresence::Disconnected => "disconnected",
    }
}

pub(crate) fn event(event: skywalk::CoreEvent) -> FfiEvent {
    match event {
        skywalk::CoreEvent::PresenceChanged {
            endpoint_id,
            presence,
        } => FfiEvent::PresenceChanged {
            endpoint_id,
            presence: presence_label(presence).to_string(),
        },
        skywalk::CoreEvent::RouteChanged { endpoint_id, route } => {
            FfiEvent::RouteChanged { endpoint_id, route }
        }
        skywalk::CoreEvent::PeerAvailabilityChanged { endpoint_id } => {
            FfiEvent::PeerAvailabilityChanged { endpoint_id }
        }
        skywalk::CoreEvent::HostingChanged { hosting } => FfiEvent::HostingChanged { hosting },
        skywalk::CoreEvent::FolderChanged { watch } => FfiEvent::FolderChanged { watch },
        skywalk::CoreEvent::SystemActionScheduled {
            operation_id,
            action,
            endpoint_id,
            remaining_ms,
        } => FfiEvent::SystemActionScheduled {
            operation_id,
            action: action.into(),
            endpoint_id,
            remaining_ms,
        },
        skywalk::CoreEvent::SystemActionEnded {
            operation_id,
            state,
        } => FfiEvent::SystemActionEnded {
            operation_id,
            state: state.into(),
        },
        skywalk::CoreEvent::DevicePaired { endpoint_id } => FfiEvent::DevicePaired { endpoint_id },
        skywalk::CoreEvent::DeviceAuthorized { endpoint_id } => {
            FfiEvent::DeviceAuthorized { endpoint_id }
        }
        skywalk::CoreEvent::DeviceRevoked { endpoint_id } => {
            FfiEvent::DeviceRevoked { endpoint_id }
        }
        skywalk::CoreEvent::DeviceUnpaired { endpoint_id } => {
            FfiEvent::DeviceUnpaired { endpoint_id }
        }
        skywalk::CoreEvent::ControlRequested { endpoint_id } => {
            FfiEvent::ControlRequested { endpoint_id }
        }
        skywalk::CoreEvent::ControlRequestEnded { endpoint_id } => {
            FfiEvent::ControlRequestEnded { endpoint_id }
        }
        skywalk::CoreEvent::ControlCheck { endpoint_id, check } => {
            FfiEvent::ControlCheck { endpoint_id, check }
        }
        skywalk::CoreEvent::AdmissionRequested {
            request_id,
            endpoint_id,
            remaining_ms,
        } => FfiEvent::AdmissionRequested {
            request_id,
            endpoint_id,
            remaining_ms,
        },
        skywalk::CoreEvent::AdmissionRequestEnded { request_id } => {
            FfiEvent::AdmissionRequestEnded { request_id }
        }
        skywalk::CoreEvent::AdmissionWaiting {
            endpoint_id,
            waiting,
        } => FfiEvent::AdmissionWaiting {
            endpoint_id,
            waiting,
        },
        skywalk::CoreEvent::AddressesUpdated { endpoint_id } => {
            FfiEvent::AddressesUpdated { endpoint_id }
        }
        skywalk::CoreEvent::PeerRenamed {
            endpoint_id,
            hostname,
        } => FfiEvent::PeerRenamed {
            endpoint_id,
            hostname,
        },
        skywalk::CoreEvent::SessionChanged {
            id,
            generation,
            role,
            phase,
            peer_id,
        } => FfiEvent::SessionChanged {
            id,
            generation,
            role: session_role(role),
            phase: session_phase(&phase),
            peer_id,
        },
        skywalk::CoreEvent::ServiceChanged { service } => FfiEvent::ServiceChanged {
            service: service.into(),
        },
        skywalk::CoreEvent::HostedServiceChanged { service } => FfiEvent::HostedServiceChanged {
            service: service.into(),
        },
        skywalk::CoreEvent::InputFailed { id, message } => FfiEvent::InputFailed {
            id,
            message: message.to_string(),
        },
        skywalk::CoreEvent::DesktopClipboardReceived { service } => {
            FfiEvent::DesktopClipboardReceived {
                service: service.into(),
            }
        }
        skywalk::CoreEvent::TopologyChanged { revision } => FfiEvent::TopologyChanged { revision },
        skywalk::CoreEvent::HostLocked { locked } => FfiEvent::HostLocked { locked },
    }
}

pub(crate) fn display_record(display: &skywalk::DisplayInfo) -> FfiDisplay {
    FfiDisplay {
        id: display.id,
        origin_x: display.origin_x,
        origin_y: display.origin_y,
        width: display.width,
        height: display.height,
        rotation_deg: display.rotation_deg,
        scale_percent: display.scale_percent,
        revision: display.revision,
    }
}

pub(crate) fn display_info(display: &FfiDisplay) -> skywalk::DisplayInfo {
    skywalk::DisplayInfo {
        id: display.id,
        origin_x: display.origin_x,
        origin_y: display.origin_y,
        width: display.width,
        height: display.height,
        rotation_deg: display.rotation_deg,
        scale_percent: display.scale_percent,
        revision: display.revision,
    }
}

/// Per-owner pointer policy; 100 percent leaves relative device counts unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FfiPointerSettings {
    pub sensitivity_percent: u16,
    pub reverse_wheel: bool,
    pub swap_buttons: bool,
}
impl From<FfiPointerSettings> for skywalk::PointerSettings {
    fn from(value: FfiPointerSettings) -> Self {
        Self {
            sensitivity_percent: value.sensitivity_percent,
            reverse_wheel: value.reverse_wheel,
            swap_buttons: value.swap_buttons,
        }
    }
}
impl From<skywalk::PointerSettings> for FfiPointerSettings {
    fn from(value: skywalk::PointerSettings) -> Self {
        Self {
            sensitivity_percent: value.sensitivity_percent,
            reverse_wheel: value.reverse_wheel,
            swap_buttons: value.swap_buttons,
        }
    }
}

fn serialize_u64<S: serde::Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&value.to_string())
}

#[cfg(test)]
mod bridge_serialization_tests {
    use super::*;
    #[test]
    fn facade_codec_values_preserve_wire_shapes_and_all_probe_fields() {
        let mut caps = skywalk::VideoCodecCaps::h264_full(4096, 2160, "probe");
        caps.chroma444 = true;
        caps.hardware = true;
        caps.additional = skywalk::VideoCodec::ALL
            .into_iter()
            .map(|codec| skywalk::CodecSupport {
                codec,
                encode: true,
                decode: false,
                hardware: false,
            })
            .collect();
        let facade: FfiVideoCodecCaps = caps.clone().into();
        assert_eq!(
            serde_json::to_value(&facade).unwrap(),
            serde_json::to_value(&caps).unwrap()
        );
        assert_eq!(skywalk::VideoCodecCaps::from(facade), caps);
    }

    #[test]
    fn facade_frames_preserve_source_and_revalidate_mutable_payload_without_logging_it() {
        for codec in skywalk::VideoCodec::ALL {
            let original =
                skywalk::EncodedFrame::new(codec, true, u64::MAX, b"private pixels".to_vec())
                    .unwrap()
                    .with_source(u64::MAX, u64::MAX);
            let mut facade: FfiEncodedFrame = original.clone().into();
            let debug = format!("{facade:?}");
            assert!(debug.contains("payload_len"));
            assert!(!debug.contains("payload:"));
            assert_eq!(facade.clone().into_core().unwrap(), original);
            facade.payload.clear();
            assert!(matches!(
                facade.into_core(),
                Err(FfiError::InvalidSetting { .. })
            ));
        }
    }

    #[test]
    fn facade_policy_defaults_and_round_trips_preserve_core_meanings() {
        let system = skywalk::SystemPolicy::default();
        let facade = crate::FfiSystemPolicy::default();
        assert_eq!(skywalk::SystemPolicy::from(facade), system);
        assert!(facade.allow_lock);
        let power = skywalk::power::PowerPolicy {
            incoming_display: true,
            outgoing_system: true,
            incoming_idle_secs: 86400,
            outgoing_idle_secs: 1,
            lock_after_control: true,
            ..Default::default()
        };
        let facade: crate::FfiPowerPolicy = power.into();
        assert_eq!(
            serde_json::to_value(facade).unwrap(),
            serde_json::to_value(power).unwrap()
        );
        assert_eq!(skywalk::power::PowerPolicy::from(facade), power);
        assert_eq!(
            skywalk::power::PowerPolicy::from(crate::FfiPowerPolicy::default()),
            skywalk::power::PowerPolicy::default()
        );
        assert!(matches!(
            to_quality(FfiQuality {
                max_bitrate_kbps: 0,
                max_frame_rate: 30,
                max_width: 1920,
                max_height: 1080
            }),
            Err(FfiError::InvalidSetting { .. })
        ));
    }

    #[test]
    fn pairing_handles_and_expiry_are_lossless_strings() {
        let preview = FfiPairingPreview {
            id: u64::MAX,
            endpoint_id: "peer".into(),
            check: "123456".into(),
            expires_at_ms: u64::MAX,
        };
        let value = serde_json::to_value(preview).unwrap();
        assert_eq!(value["id"], u64::MAX.to_string());
        assert_eq!(value["expires_at_ms"], u64::MAX.to_string());
    }
    #[test]
    fn session_ownership_is_lossless_across_json() {
        let session = FfiSessionInfo {
            id: u64::MAX,
            generation: u64::MAX,
            role: FfiSessionRole::Controller,
            phase: FfiSessionPhase::Active,
            peer_id: "peer".into(),
        };
        let value = serde_json::to_value(session).unwrap();
        assert_eq!(value["id"], u64::MAX.to_string());
        assert_eq!(value["generation"], u64::MAX.to_string());
    }
}

/// Saved codec preference for new outgoing Desktop owners.
#[derive(Debug, Clone, Copy)]
pub enum FfiCodecPreference {
    /// Choose a common codec automatically.
    Auto,
    /// Require H.264.
    H264,
    /// Require H.265.
    H265,
    /// Require VP8.
    Vp8,
    /// Require VP9.
    Vp9,
    /// Require AV1.
    Av1,
}
impl From<FfiCodecPreference> for Option<skywalk::VideoCodec> {
    fn from(value: FfiCodecPreference) -> Self {
        match value {
            FfiCodecPreference::Auto => None,
            FfiCodecPreference::H264 => Some(skywalk::VideoCodec::H264),
            FfiCodecPreference::H265 => Some(skywalk::VideoCodec::H265),
            FfiCodecPreference::Vp8 => Some(skywalk::VideoCodec::Vp8),
            FfiCodecPreference::Vp9 => Some(skywalk::VideoCodec::Vp9),
            FfiCodecPreference::Av1 => Some(skywalk::VideoCodec::Av1),
        }
    }
}
