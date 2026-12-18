// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The macOS application bundle.
//!
//! `Skywalk.app` holds the release program as `Contents/MacOS/skywalk`, the `Info.plist` that
//! names it, claims invitation files and explains each permission it asks for, the icon
//! `actool` compiles from the Icon Composer document, the notices and the relink source. It is
//! signed with the hardened runtime and the entitlements below: ad-hoc unless an identity is
//! given, because a Developer ID signature reads the keychain.
//!
//! The disk image holds the application beside a link to /Applications.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::plist::{self, Value, dictionary};
use crate::product::Product;
use crate::{Error, relink, run};
use skywalk_product::Channel;

type UsageDescriptions = std::collections::BTreeMap<String, String>;

const PERMISSION_KEYS: [&str; 4] = [
    "NSCameraUsageDescription",
    "NSMicrophoneUsageDescription",
    "NSAudioCaptureUsageDescription",
    "NSLocalNetworkUsageDescription",
];

/// Reads the native permission text for each language bundled in the workbench.
fn usage_descriptions(root: &Path, language: &str) -> Result<UsageDescriptions, Error> {
    let path = root
        .join("assets/apple/Skywalk/locales")
        .join(format!("{language}.json"));
    let bytes = std::fs::read(&path).map_err(|error| Error::io(&path, error))?;
    let messages: UsageDescriptions = serde_json::from_slice(&bytes)
        .map_err(|error| Error::io(&path, std::io::Error::other(error)))?;
    if let Some(key) = messages
        .keys()
        .find(|key| !PERMISSION_KEYS.contains(&key.as_str()))
    {
        return Err(Error::io(
            &path,
            std::io::Error::other(format!("unknown permission key {key}")),
        ));
    }
    for key in PERMISSION_KEYS {
        if messages
            .get(key)
            .is_none_or(|value| value.trim().is_empty())
        {
            return Err(Error::io(
                &path,
                std::io::Error::other(format!("missing {key}")),
            ));
        }
    }
    Ok(messages)
}

fn write_localizations(root: &Path, resources: &Path) -> Result<(), Error> {
    let locales = root.join("crates/skywalk-workbench/locales");
    for entry in std::fs::read_dir(&locales).map_err(|error| Error::io(&locales, error))? {
        let path = entry.map_err(|error| Error::io(&locales, error))?.path();
        if !path.is_dir() {
            continue;
        }
        let language = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| Error::io(&path, std::io::Error::other("invalid locale name")))?;
        let descriptions = usage_descriptions(root, language)?;
        let strings = Value::Dictionary(
            descriptions
                .into_iter()
                .map(|(key, value)| (key, value.into()))
                .collect(),
        );
        let folder = resources.join(format!("{language}.lproj"));
        create(&folder)?;
        write(
            &folder.join("InfoPlist.strings"),
            &plist::document(&strings),
        )?;
    }
    Ok(())
}

/// Notices under `assets/licenses` that concern only the Windows build's toolchain runtime.
const WINDOWS_ONLY_NOTICES: [&str; 3] = [
    "gcc-gpl.txt",
    "gcc-runtime-exception.txt",
    "mingw-runtime.txt",
];

#[derive(Debug, Default, PartialEq)]
pub struct Options {
    signature: Signature,
    dmg: bool,
    notarize: Option<String>,
    channel: Channel,
}

#[derive(Debug, Default, PartialEq)]
enum Signature {
    #[default]
    AdHoc,
    Identity(String),
}

impl Options {
    pub fn parse(arguments: impl Iterator<Item = String>) -> Result<Self, Error> {
        let mut options = Options::default();
        let mut arguments = arguments.peekable();
        while let Some(argument) = arguments.next() {
            let mut value = |name: &str| {
                arguments
                    .next()
                    .ok_or_else(|| Error::Usage(format!("{name} needs a value.")))
            };
            match argument.as_str() {
                "--universal" => {
                    return Err(Error::Unsupported(
                        "The native codecs currently support only Apple silicon on macOS.",
                    ));
                }
                "--sign" => options.signature = Signature::Identity(value("--sign")?),
                "--dmg" => options.dmg = true,
                "--notarize" => options.notarize = Some(value("--notarize")?),
                "--pre" if options.channel == Channel::Stable => {
                    options.channel = Channel::PreRelease
                }
                "--dev" if options.channel == Channel::Stable => options.channel = Channel::Dev,
                "--pre" | "--dev" => {
                    return Err(Error::Usage("choose a single build channel".into()));
                }
                other => return Err(Error::Usage(format!("{other} is not an option."))),
            }
        }
        if options.notarize.is_some() && (options.signature == Signature::AdHoc || !options.dmg) {
            return Err(Error::Usage(
                "Notarizing needs a Developer ID signature and a disk image: add --sign and --dmg."
                    .into(),
            ));
        }
        Ok(options)
    }
}

/// Builds and bundles the application, returning what it made.
pub fn bundle(root: &Path, product: &Product, options: &Options) -> Result<Vec<PathBuf>, Error> {
    if !cfg!(target_os = "macos") {
        return Err(Error::Unsupported(
            "The macOS application is bundled on macOS, which has actool and codesign.",
        ));
    }
    let output = root.join("target/bundle/macos");
    let program = release_program(root, product, options)?;

    let identity = options.channel;
    let app = output.join(format!("{}.app", identity.name()));
    remove(&app)?;
    let contents = app.join("Contents");
    let resources = contents.join("Resources");
    create(&contents.join("MacOS"))?;
    create(&resources)?;

    let installed = contents.join("MacOS").join(identity.stem());
    copy(&program, &installed)?;
    run(Command::new("cmp").arg(&program).arg(&installed))?;
    write(
        &contents.join("Info.plist"),
        &plist::document(&info(product, identity, &usage_descriptions(root, "en")?)),
    )?;
    write(&contents.join("PkgInfo"), "APPL????")?;
    compile_icon(root, product, identity, &resources, &output)?;
    write_localizations(root, &resources)?;
    copy_notices(root, &resources.join("licenses"), options.channel)?;
    relink::copy_sources(root, &resources.join("relink/source"))?;
    // Signing changes the executable. Keep the identity of the input to
    // signing alongside the source and verify the signed bundle separately.
    let digest = crate::run_output(Command::new("shasum").args(["-a", "256"]).arg(&installed))?;
    let hash = digest
        .split_whitespace()
        .next()
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(Error::Unsupported(
            "Could not verify the bundle program digest.",
        ))?;
    let build = serde_json::json!({
        "target": TARGET,
        "profile": options.channel.profile(),
        "channel": options.channel.slug(),
        "beforeSigningSha256": hash,
    });
    write(&resources.join("relink/build.json"), &build.to_string())?;

    let entitlements = output.join("entitlements.plist");
    write(&entitlements, &plist::document(&self::entitlements()))?;
    sign(&app, Some(&entitlements), &options.signature)?;
    run(Command::new("codesign")
        .args(["--verify", "--strict"])
        .arg(&app))?;

    let mut made = vec![app.clone()];
    if options.dmg {
        let image = disk_image(identity, &app, &output, &options.signature)?;
        if let Some(profile) = &options.notarize {
            notarize(&image, profile)?;
        }
        made.push(image);
    }
    Ok(made)
}

const TARGET: &str = "aarch64-apple-darwin";

/// Use the binary reported by this invocation, including a fresh build served
/// from Cargo's cache. The target directory can be set outside the workspace.
fn release_program(root: &Path, product: &Product, options: &Options) -> Result<PathBuf, Error> {
    let targets = &product.platforms.darwin.targets;
    if targets.len() != 1 || targets[0].rust_target != TARGET {
        return Err(Error::Unsupported(
            "Expected one Apple silicon target in product.json.",
        ));
    }
    let mut cargo = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    cargo.current_dir(root).args([
        "build",
        "--locked",
        "--message-format=json-render-diagnostics",
        "--target",
        TARGET,
        "--profile",
        options.channel.profile(),
        "-p",
        "skywalk-workbench",
        "--bin",
        "skywalk-workbench",
    ]);
    if let Some(feature) = options.channel.feature() {
        cargo.args(["--features", feature]);
    }
    let program = executable(root, &crate::run_output(&mut cargo)?, options.channel)?;
    run(Command::new("lipo")
        .arg(&program)
        .args(["-verify_arch", "arm64"]))?;
    Ok(program)
}

fn executable(root: &Path, messages: &str, channel: Channel) -> Result<PathBuf, Error> {
    #[derive(serde::Deserialize)]
    struct Artifact {
        reason: String,
        manifest_path: PathBuf,
        executable: Option<PathBuf>,
        target: Target,
        features: Vec<String>,
    }
    #[derive(serde::Deserialize)]
    struct Target {
        name: String,
        kind: Vec<String>,
    }
    let manifest = root.join("crates/skywalk-workbench/Cargo.toml");
    let mut matches = messages.lines().filter_map(|line| {
        let artifact: Artifact = serde_json::from_str(line).ok()?;
        if artifact.reason == "compiler-artifact"
            && artifact.manifest_path == manifest
            && artifact.target.name == "skywalk-workbench"
            && artifact.target.kind.iter().any(|kind| kind == "bin")
            && Channel::from_features(
                artifact.features.iter().any(|f| f == "pre-channel"),
                artifact.features.iter().any(|f| f == "dev-channel"),
                false,
            ) == Some(channel)
        {
            artifact.executable
        } else {
            None
        }
    });
    let missing = Error::Unsupported("Cargo did not report the expected workbench executable.");
    let path = matches.next().ok_or(missing)?;
    if matches.next().is_some()
        || !path.is_absolute()
        || !path.ends_with(
            Path::new(TARGET)
                .join(channel.profile())
                .join("skywalk-workbench"),
        )
    {
        return Err(Error::Unsupported(
            "Cargo reported ambiguous workbench executables.",
        ));
    }
    Ok(path)
}

fn info(product: &Product, identity: Channel, descriptions: &UsageDescriptions) -> Value {
    let darwin = &product.platforms.darwin;
    let invitation = &product.invitation;
    let version = env!("CARGO_PKG_VERSION");
    let mut entries = vec![
        ("CFBundleDevelopmentRegion", "en".into()),
        ("CFBundleDisplayName", identity.name().into()),
        ("CFBundleExecutable", identity.stem().into()),
        ("CFBundleIconFile", "AppIcon".into()),
        ("CFBundleIconName", "AppIcon".into()),
        ("CFBundleIdentifier", identity.id().into()),
        ("CFBundleInfoDictionaryVersion", "6.0".into()),
        ("CFBundleName", identity.name().into()),
        ("CFBundlePackageType", "APPL".into()),
        ("CFBundleShortVersionString", version.into()),
        ("CFBundleVersion", version.into()),
        (
            "LSApplicationCategoryType",
            "public.app-category.utilities".into(),
        ),
        (
            "LSMinimumSystemVersion",
            darwin.minimum_system_version.as_str().into(),
        ),
        ("NSHighResolutionCapable", true.into()),
        (
            "NSHumanReadableCopyright",
            format!("© 2026 {}", product.publisher_name).into(),
        ),
        ("NSPrincipalClass", "NSApplication".into()),
        ("NSSupportsAutomaticGraphicsSwitching", true.into()),
        (
            "CFBundleDocumentTypes",
            Value::Array(vec![dictionary([
                ("CFBundleTypeName", invitation.name.as_str().into()),
                ("CFBundleTypeRole", "Viewer".into()),
                (
                    "LSHandlerRank",
                    if identity == Channel::Stable {
                        "Owner"
                    } else {
                        "Alternate"
                    }
                    .into(),
                ),
                (
                    "LSItemContentTypes",
                    Value::Array(vec![product.invitation_type().into()]),
                ),
            ])]),
        ),
        (
            if identity == Channel::Stable {
                "UTExportedTypeDeclarations"
            } else {
                "UTImportedTypeDeclarations"
            },
            Value::Array(vec![dictionary([
                ("UTTypeIdentifier", product.invitation_type().into()),
                ("UTTypeDescription", invitation.name.as_str().into()),
                ("UTTypeConformsTo", Value::Array(vec!["public.data".into()])),
                (
                    "UTTypeTagSpecification",
                    dictionary([
                        (
                            "public.filename-extension",
                            Value::Array(vec![invitation.extension.as_str().into()]),
                        ),
                        (
                            "public.mime-type",
                            Value::Array(vec![invitation.mime_type.as_str().into()]),
                        ),
                    ]),
                ),
            ])]),
        ),
    ];
    entries.extend(
        descriptions
            .iter()
            .map(|(key, text)| (key.as_str(), text.as_str().into())),
    );
    Value::Dictionary(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

/// What the hardened runtime allows: the camera and microphone Skywalk shares. Each also needs
/// its usage description in `Info.plist`.
fn entitlements() -> Value {
    dictionary([
        ("com.apple.security.device.camera", true.into()),
        ("com.apple.security.device.audio-input", true.into()),
    ])
}

/// Compiles the Icon Composer document into `AppIcon.icns` and the asset catalog macOS 26
/// draws its layered icon from. An Xcode older than 26 cannot read the document; the
/// application then gets a flat `AppIcon.icns` made from the fallback picture.
fn compile_icon(
    root: &Path,
    product: &Product,
    channel: Channel,
    resources: &Path,
    output: &Path,
) -> Result<(), Error> {
    let darwin = &product.platforms.darwin;
    let folder = root.join(&darwin.icon_directory).join(channel.stem());
    let version = crate::run_output(&mut Command::new("xcodebuild").arg("-version"))?;
    let major = version
        .strip_prefix("Xcode ")
        .and_then(|v| v.split(['.', '\n']).next())
        .and_then(|n| n.parse::<u32>().ok())
        .ok_or(Error::Unsupported("Could not determine the Xcode version."))?;
    if major < 26 {
        return flat_icon(
            &folder.join("fallback.png"),
            &resources.join("AppIcon.icns"),
            output,
        );
    }
    run(Command::new("xcrun")
        .arg("actool")
        .arg(folder.join("AppIcon.icon"))
        .arg("--compile")
        .arg(resources)
        .args(["--platform", "macosx", "--app-icon", "AppIcon"])
        .args([
            "--minimum-deployment-target",
            &darwin.minimum_system_version,
        ])
        .arg("--output-partial-info-plist")
        .arg(output.join("icon.plist"))
        .args(["--output-format", "human-readable-text"])
        .stdout(std::process::Stdio::null()))?;
    if !resources.join("Assets.car").is_file() || !resources.join("AppIcon.icns").is_file() {
        return Err(Error::Unsupported(
            "Icon Composer did not generate both macOS icon resources.",
        ));
    }
    Ok(())
}

/// Makes an `.icns` from a 1024-pixel square picture, with each size `iconutil` expects.
fn flat_icon(picture: &Path, icns: &Path, output: &Path) -> Result<(), Error> {
    let set = output.join("AppIcon.iconset");
    remove(&set)?;
    create(&set)?;
    for points in [16, 32, 128, 256, 512] {
        for (scale, suffix) in [(1, ""), (2, "@2x")] {
            let pixels = (points * scale).to_string();
            run(Command::new("sips")
                .args(["-z", &pixels, &pixels])
                .arg(picture)
                .arg("--out")
                .arg(set.join(format!("icon_{points}x{points}{suffix}.png")))
                .stdout(std::process::Stdio::null()))?;
        }
    }
    run(Command::new("iconutil")
        .args(["--convert", "icns", "--output"])
        .arg(icns)
        .arg(&set))?;
    remove(&set)
}

/// The project's license and the notices of what the program is built with.
fn copy_notices(root: &Path, licenses: &Path, channel: Channel) -> Result<(), Error> {
    create(&licenses.join("native-codecs"))?;
    copy(&root.join("LICENSE"), &licenses.join("skywalk.txt"))?;
    copy(
        &root.join("assets/icons/phosphor/LICENSE"),
        &licenses.join("phosphor-icons.txt"),
    )?;
    let notices = root.join("assets/licenses");
    let entries = std::fs::read_dir(&notices).map_err(|source| Error::io(&notices, source))?;
    for entry in entries {
        let entry = entry.map_err(|source| Error::io(&notices, source))?;
        let name = entry.file_name();
        if WINDOWS_ONLY_NOTICES.iter().any(|skipped| name == *skipped) {
            continue;
        }
        let destination = licenses.join("native-codecs").join(&name);
        if name == "native-codecs.txt" {
            let text = std::fs::read_to_string(entry.path())
                .map_err(|source| Error::io(&entry.path(), source))?;
            std::fs::write(&destination, relink_instructions(&text, channel)?)
                .map_err(|source| Error::io(&destination, source))?;
        } else {
            copy(&entry.path(), &destination)?;
        }
    }
    Ok(())
}

fn relink_instructions(text: &str, channel: Channel) -> Result<String, Error> {
    let invalid = Error::Unsupported("The native codec notice is missing relink instructions.");
    let (preamble, instructions) = text
        .split_once("2. From relink/source, run:")
        .ok_or(invalid)?;
    let (_, prerequisites) =
        instructions
            .split_once("Build prerequisites:")
            .ok_or(Error::Unsupported(
                "The native codec notice is missing its prerequisites.",
            ))?;
    let name = channel.name();
    let stem = channel.stem();
    let profile = channel.profile();
    let feature = channel
        .feature()
        .map(|name| format!(" --features {name}"))
        .unwrap_or_default();
    Ok(format!(
        "{preamble}2. From relink/source, run:\n   \
        cargo build --locked --profile {profile} --target {TARGET}{feature} \
        --target-dir target/relink -p skywalk-workbench --bin skywalk-workbench\n\
        3. Close {name} and replace Contents/MacOS/{stem} with:\n   \
        target/relink/{TARGET}/{profile}/skywalk-workbench\n\n\
        Build prerequisites:{prerequisites}"
    ))
}

fn sign(path: &Path, entitlements: Option<&Path>, signature: &Signature) -> Result<(), Error> {
    let mut codesign = Command::new("codesign");
    codesign.args(["--force", "--options", "runtime"]);
    if let Some(entitlements) = entitlements {
        codesign.arg("--entitlements").arg(entitlements);
    }
    match signature {
        Signature::AdHoc => codesign.args(["--sign", "-"]),
        Signature::Identity(identity) => codesign.args(["--timestamp", "--sign", identity]),
    };
    run(codesign.arg(path))
}

fn disk_image(
    identity: Channel,
    app: &Path,
    output: &Path,
    signature: &Signature,
) -> Result<PathBuf, Error> {
    let staging = output.join("dmg");
    remove(&staging)?;
    create(&staging)?;
    let name = app.file_name().expect("the application has a name");
    // `ditto` keeps the signature's extended attributes and symbolic links as they are.
    run(Command::new("ditto").arg(app).arg(staging.join(name)))?;
    link_applications(&staging)?;

    let architecture = "arm64";
    let image = output.join(format!(
        "{}-{}-{architecture}.dmg",
        identity.name().replace(' ', "-"),
        env!("CARGO_PKG_VERSION")
    ));
    run(Command::new("hdiutil")
        .args(["create", "-quiet", "-ov", "-format", "UDZO", "-volname"])
        .arg(identity.name())
        .arg("-srcfolder")
        .arg(&staging)
        .arg(&image))?;
    remove(&staging)?;
    if let Signature::Identity(_) = signature {
        sign(&image, None, signature)?;
    }
    Ok(image)
}

/// The link to `/Applications` an application is dragged onto.
fn link_applications(folder: &Path) -> Result<(), Error> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink("/Applications", folder.join("Applications"))
        .map_err(|source| Error::io(folder, source));
    #[cfg(not(unix))]
    {
        let _ = folder;
        Err(Error::Unsupported("A disk image is made on macOS."))
    }
}

fn notarize(image: &Path, profile: &str) -> Result<(), Error> {
    run(Command::new("xcrun")
        .args([
            "notarytool",
            "submit",
            "--wait",
            "--keychain-profile",
            profile,
        ])
        .arg(image))?;
    run(Command::new("xcrun").args(["stapler", "staple"]).arg(image))
}

fn create(path: &Path) -> Result<(), Error> {
    std::fs::create_dir_all(path).map_err(|source| Error::io(path, source))
}

fn copy(from: &Path, to: &Path) -> Result<(), Error> {
    std::fs::copy(from, to)
        .map(drop)
        .map_err(|source| Error::io(from, source))
}

fn write(path: &Path, text: &str) -> Result<(), Error> {
    std::fs::write(path, text).map_err(|source| Error::io(path, source))
}

/// Removes an earlier output, which only this task makes.
fn remove(path: &Path) -> Result<(), Error> {
    match std::fs::remove_dir_all(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(Error::io(path, error)),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_requested_artifact_and_channel_can_be_bundled() -> Result<(), Error> {
        let root = crate::workspace_root();
        let path = std::env::temp_dir()
            .join("custom target")
            .join(TARGET)
            .join(Channel::Dev.profile())
            .join("skywalk-workbench");
        let message = serde_json::json!({
            "reason":"compiler-artifact",
            "manifest_path": root.join("crates/skywalk-workbench/Cargo.toml"),
            "target":{"name":"skywalk-workbench","kind":["bin"]},
            "executable":path,"features":["dev-channel"]
        })
        .to_string();
        assert_eq!(executable(&root, &message, Channel::Dev)?, path);
        assert!(executable(&root, &message, Channel::Stable).is_err());
        assert!(executable(&root.join("elsewhere"), &message, Channel::Dev).is_err());
        assert!(
            executable(
                &root,
                &message.replace(TARGET, "wrong-target"),
                Channel::Dev
            )
            .is_err()
        );
        assert!(
            executable(
                &root,
                &message.replace(Channel::Dev.profile(), "release"),
                Channel::Dev
            )
            .is_err()
        );
        assert!(executable(&root, &format!("{message}\n{message}"), Channel::Dev).is_err());
        assert!(executable(&root, "{}", Channel::Stable).is_err());
        assert!(relink_instructions("", Channel::Stable).is_err());
        assert!(Options::parse(["--universal".to_owned()].into_iter()).is_err());
        let source = include_str!("../../../assets/licenses/native-codecs.txt");
        for channel in Channel::ALL {
            let notice = relink_instructions(source, channel)?;
            assert!(!notice.contains("on Windows, add"));
            assert_eq!(
                notice.contains("--features pre-channel"),
                channel == Channel::PreRelease
            );
            assert!(notice.contains(&format!(
                "--profile {} --target {TARGET}",
                channel.profile()
            )));
            assert_eq!(
                notice.contains("--features dev-channel"),
                channel == Channel::Dev
            );
            assert!(notice.contains(&format!(
                "target/relink/{TARGET}/{}/skywalk-workbench",
                channel.profile()
            )));
        }
        Ok(())
    }

    fn english() -> UsageDescriptions {
        usage_descriptions(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."), "en").unwrap()
    }

    fn product() -> Product {
        Product::read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
    }

    fn entry<'a>(value: &'a Value, key: &str) -> &'a Value {
        let Value::Dictionary(entries) = value else {
            panic!("not a dictionary");
        };
        &entries.iter().find(|(name, _)| name == key).unwrap().1
    }

    #[test]
    fn the_application_claims_invitation_files_by_their_exported_type() {
        let product = product();
        let info = info(&product, Channel::Stable, &english());
        let Value::Array(documents) = entry(&info, "CFBundleDocumentTypes") else {
            panic!("no document types");
        };
        let Value::Array(declared) = entry(&info, "UTExportedTypeDeclarations") else {
            panic!("no exported types");
        };
        let claimed = entry(&documents[0], "LSItemContentTypes");
        assert_eq!(
            claimed,
            &Value::Array(vec![entry(&declared[0], "UTTypeIdentifier").clone()])
        );
        assert_eq!(
            entry(
                entry(&declared[0], "UTTypeTagSpecification"),
                "public.filename-extension"
            ),
            &Value::Array(vec!["skywalk".into()])
        );
        assert_eq!(entry(&info, "CFBundleExecutable"), &Value::from("skywalk"));
    }

    #[test]
    fn every_entitlement_has_its_usage_description() {
        let product = product();
        let info = info(&product, Channel::Stable, &english());
        let Value::Dictionary(entitlements) = entitlements() else {
            panic!("not a dictionary");
        };
        for (entitlement, description) in [
            (
                "com.apple.security.device.camera",
                "NSCameraUsageDescription",
            ),
            (
                "com.apple.security.device.audio-input",
                "NSMicrophoneUsageDescription",
            ),
        ] {
            assert!(entitlements.iter().any(|(name, _)| name == entitlement));
            assert!(matches!(entry(&info, description), Value::String(_)));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn bundled_languages_include_the_permission_prompts() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let resources =
            std::env::temp_dir().join(format!("skywalk-locales-{}", std::process::id()));
        write_localizations(&root, &resources).unwrap();
        let output = Command::new("plutil")
            .args(["-convert", "json", "-o", "-"])
            .arg(resources.join("en.lproj/InfoPlist.strings"))
            .output()
            .unwrap();
        assert!(output.status.success());
        let installed: UsageDescriptions = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(installed, english());
        remove(&resources).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_flat_icon_is_made_from_the_fallback_picture() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let output =
            std::env::temp_dir().join(format!("skywalk-xtask-icon-{}", std::process::id()));
        create(&output).unwrap();
        let icns = output.join("AppIcon.icns");
        flat_icon(
            &root
                .join(&product().platforms.darwin.icon_directory)
                .join("skywalk/fallback.png"),
            &icns,
            &output,
        )
        .unwrap();
        let header = std::fs::read(&icns).unwrap();
        remove(&output).unwrap();
        assert_eq!(&header[..4], b"icns");
    }

    #[test]
    fn preview_builds_offer_to_open_invitations_without_claiming_ownership() {
        for channel in [Channel::PreRelease, Channel::Dev] {
            let info = info(&product(), channel, &english());
            let Value::Array(types) = entry(&info, "CFBundleDocumentTypes") else {
                panic!("missing document type")
            };
            assert_eq!(entry(&types[0], "LSHandlerRank"), &Value::from("Alternate"));
            assert_eq!(
                entry(&info, "CFBundleExecutable"),
                &Value::from(channel.stem())
            );
            assert!(matches!(
                entry(&info, "UTImportedTypeDeclarations"),
                Value::Array(_)
            ));
        }
    }

    #[test]
    fn a_development_bundle_is_another_application() {
        let product = product();
        let dev = Options {
            channel: Channel::Dev,
            ..Options::default()
        };
        let info = info(&product, dev.channel, &english());
        assert_eq!(
            entry(&info, "CFBundleIdentifier"),
            &Value::from("fr.sudosy.skywalk.dev")
        );
        assert_eq!(entry(&info, "CFBundleName"), &Value::from("Skywalk Dev"));
    }

    #[test]
    fn notarizing_needs_an_identity_and_a_disk_image() {
        let parse = |arguments: &[&str]| {
            Options::parse(arguments.iter().map(|argument| argument.to_string()))
        };
        assert!(parse(&["--notarize", "release"]).is_err());
        assert!(parse(&["--notarize", "release", "--dmg"]).is_err());
        assert_eq!(
            parse(&["--sign", "Developer ID", "--dmg", "--notarize", "release"]).unwrap(),
            Options {
                signature: Signature::Identity("Developer ID".into()),
                dmg: true,
                notarize: Some("release".into()),
                ..Options::default()
            }
        );
        assert!(parse(&["--sign"]).is_err());
        assert_eq!(parse(&["--pre"]).unwrap().channel, Channel::PreRelease);
        assert!(parse(&["--pre", "--dev"]).is_err());
        assert!(parse(&["--dev", "--pre"]).is_err());
    }
}
