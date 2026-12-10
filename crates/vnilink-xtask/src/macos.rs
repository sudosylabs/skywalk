// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The macOS application bundle.
//!
//! `VniLink.app` holds the release program as `Contents/MacOS/VniLink`, the `Info.plist` that
//! names it, claims invitation files and explains each permission it asks for, the icon
//! `actool` compiles from the Icon Composer document, the notices and the relink source. It is
//! signed with the hardened runtime and the entitlements below: ad-hoc unless an identity is
//! given, because a Developer ID signature reads the keychain.
//!
//! The disk image holds the application beside a link to `/Applications`. Arranging its window
//! over `assets/apple/dmg/background.png` needs Finder scripting, so it is not done here.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::plist::{self, Value, dictionary};
use crate::product::Product;
use crate::{Error, relink, run};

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
        .join("assets/apple/VniLink/locales")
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
    let locales = root.join("crates/vnilink-workbench/locales");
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
    universal: bool,
    signature: Signature,
    dmg: bool,
    notarize: Option<String>,
    no_build: bool,
    dev: bool,
}

/// The application a bundle is: the release, or a development build that keeps its own
/// installation, keychain item and permissions apart from the release's.
struct Identity {
    name: String,
    identifier: String,
}

impl Identity {
    fn of(product: &Product, options: &Options) -> Self {
        if options.dev {
            Self {
                name: format!("{} Dev", product.name_long),
                identifier: format!("{}.dev", product.bundle_identifier()),
            }
        } else {
            Self {
                name: product.name_long.clone(),
                identifier: product.bundle_identifier(),
            }
        }
    }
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
                "--universal" => options.universal = true,
                "--sign" => options.signature = Signature::Identity(value("--sign")?),
                "--dmg" => options.dmg = true,
                "--notarize" => options.notarize = Some(value("--notarize")?),
                "--no-build" => options.no_build = true,
                "--dev" => options.dev = true,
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
    let darwin = &product.platforms.darwin;
    let output = root.join("target/bundle/macos");
    let program = release_program(root, product, options, &output)?;

    let identity = Identity::of(product, options);
    let app = output.join(format!("{}.app", identity.name));
    remove(&app)?;
    let contents = app.join("Contents");
    let resources = contents.join("Resources");
    create(&contents.join("MacOS"))?;
    create(&resources)?;

    copy(
        &program,
        &contents.join("MacOS").join(&darwin.executable_name),
    )?;
    write(
        &contents.join("Info.plist"),
        &plist::document(&info(product, &identity, &usage_descriptions(root, "en")?)),
    )?;
    write(&contents.join("PkgInfo"), "APPL????")?;
    compile_icon(root, product, &resources, &output)?;
    write_localizations(root, &resources)?;
    copy_notices(root, &resources.join("licenses"))?;
    relink::copy_sources(root, &resources.join("relink/source"))?;

    let entitlements = output.join("entitlements.plist");
    write(&entitlements, &plist::document(&self::entitlements()))?;
    sign(&app, Some(&entitlements), &options.signature)?;
    run(Command::new("codesign")
        .args(["--verify", "--strict"])
        .arg(&app))?;

    let mut made = vec![app.clone()];
    if options.dmg {
        let image = disk_image(&identity, options, &app, &output)?;
        if let Some(profile) = &options.notarize {
            notarize(&image, profile)?;
        }
        made.push(image);
    }
    Ok(made)
}

/// Builds the workbench in release for this computer, or for every architecture joined into
/// one program, and returns where the program is.
fn release_program(
    root: &Path,
    product: &Product,
    options: &Options,
    output: &Path,
) -> Result<PathBuf, Error> {
    let targets: Vec<Option<&str>> = if options.universal {
        product
            .platforms
            .darwin
            .targets
            .iter()
            .map(|target| Some(target.rust_target.as_str()))
            .collect()
    } else {
        vec![None]
    };
    // A development bundle's program is built apart, so it never takes the release's place.
    let profile = if options.dev {
        "release-dev-channel"
    } else {
        "release"
    };
    let mut programs = Vec::new();
    for target in &targets {
        if !options.no_build {
            let mut cargo =
                Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
            cargo.current_dir(root).args([
                "build",
                "--locked",
                "--profile",
                profile,
                "-p",
                "vnilink-workbench",
            ]);
            if let Some(target) = target {
                cargo.args(["--target", target]);
            }
            if options.dev {
                cargo.args(["--features", "dev-channel"]);
            }
            run(&mut cargo)?;
        }
        let directory = match target {
            Some(target) => root.join("target").join(target).join(profile),
            None => root.join("target").join(profile),
        };
        programs.push(directory.join("vnilink-workbench"));
    }
    if let [program] = programs.as_slice() {
        return Ok(program.clone());
    }
    create(output)?;
    let universal = output.join("vnilink-workbench-universal");
    run(Command::new("lipo")
        .arg("-create")
        .arg("-output")
        .arg(&universal)
        .args(&programs))?;
    Ok(universal)
}

fn info(product: &Product, identity: &Identity, descriptions: &UsageDescriptions) -> Value {
    let darwin = &product.platforms.darwin;
    let invitation = &product.invitation;
    let version = env!("CARGO_PKG_VERSION");
    let mut entries = vec![
        ("CFBundleDevelopmentRegion", "en".into()),
        ("CFBundleDisplayName", identity.name.as_str().into()),
        ("CFBundleExecutable", darwin.executable_name.as_str().into()),
        ("CFBundleIconFile", "AppIcon".into()),
        ("CFBundleIconName", "AppIcon".into()),
        ("CFBundleIdentifier", identity.identifier.as_str().into()),
        ("CFBundleInfoDictionaryVersion", "6.0".into()),
        ("CFBundleName", identity.name.as_str().into()),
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
                ("LSHandlerRank", "Owner".into()),
                (
                    "LSItemContentTypes",
                    Value::Array(vec![product.invitation_type().into()]),
                ),
            ])]),
        ),
        (
            "UTExportedTypeDeclarations",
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

/// What the hardened runtime allows: the camera and microphone VniLink shares. Each also needs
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
    resources: &Path,
    output: &Path,
) -> Result<(), Error> {
    let darwin = &product.platforms.darwin;
    let compiled = run(Command::new("xcrun")
        .arg("actool")
        .arg(root.join(&darwin.icon))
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
        .stdout(std::process::Stdio::null()));
    if let Err(error) = compiled {
        eprintln!("xtask: {error}; the application gets the flat icon instead.");
        flat_icon(
            &root.join(&darwin.fallback_icon_source),
            &resources.join("AppIcon.icns"),
            output,
        )?;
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
fn copy_notices(root: &Path, licenses: &Path) -> Result<(), Error> {
    create(&licenses.join("native-codecs"))?;
    copy(&root.join("LICENSE"), &licenses.join("vnilink.txt"))?;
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
        copy(&entry.path(), &licenses.join("native-codecs").join(&name))?;
    }
    Ok(())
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
    identity: &Identity,
    options: &Options,
    app: &Path,
    output: &Path,
) -> Result<PathBuf, Error> {
    let staging = output.join("dmg");
    remove(&staging)?;
    create(&staging)?;
    let name = app.file_name().expect("the application has a name");
    // `ditto` keeps the signature's extended attributes and symbolic links as they are.
    run(Command::new("ditto").arg(app).arg(staging.join(name)))?;
    link_applications(&staging)?;

    let architecture = if options.universal {
        "universal"
    } else {
        std::env::consts::ARCH
    };
    let image = output.join(format!(
        "{}-{}-{architecture}.dmg",
        identity.name.replace(' ', "-"),
        env!("CARGO_PKG_VERSION")
    ));
    run(Command::new("hdiutil")
        .args(["create", "-quiet", "-ov", "-format", "UDZO", "-volname"])
        .arg(&identity.name)
        .arg("-srcfolder")
        .arg(&staging)
        .arg(&image))?;
    remove(&staging)?;
    if let Signature::Identity(_) = options.signature {
        sign(&image, None, &options.signature)?;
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
        let info = info(
            &product,
            &Identity::of(&product, &Options::default()),
            &english(),
        );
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
            &Value::Array(vec!["vnl".into()])
        );
        assert_eq!(entry(&info, "CFBundleExecutable"), &Value::from("VniLink"));
    }

    #[test]
    fn every_entitlement_has_its_usage_description() {
        let product = product();
        let info = info(
            &product,
            &Identity::of(&product, &Options::default()),
            &english(),
        );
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
            std::env::temp_dir().join(format!("vnilink-locales-{}", std::process::id()));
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
            std::env::temp_dir().join(format!("vnilink-xtask-icon-{}", std::process::id()));
        create(&output).unwrap();
        let icns = output.join("AppIcon.icns");
        flat_icon(
            &root.join(&product().platforms.darwin.fallback_icon_source),
            &icns,
            &output,
        )
        .unwrap();
        let header = std::fs::read(&icns).unwrap();
        remove(&output).unwrap();
        assert_eq!(&header[..4], b"icns");
    }

    #[test]
    fn a_development_bundle_is_another_application() {
        let product = product();
        let dev = Options {
            dev: true,
            ..Options::default()
        };
        let info = info(&product, &Identity::of(&product, &dev), &english());
        assert_eq!(
            entry(&info, "CFBundleIdentifier"),
            &Value::from("fr.sudosy.vnilink.workbench.dev")
        );
        assert_eq!(entry(&info, "CFBundleName"), &Value::from("VniLink Dev"));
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
    }
}
