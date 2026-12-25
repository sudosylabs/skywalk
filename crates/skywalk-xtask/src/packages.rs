// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The files people download to install Skywalk on Windows and Linux. Each is made from an
//! unpacked desktop build, and each channel's installs beside the others.

use crate::{
    Error,
    distribution::{copy, create, remove, write},
    product::Product,
    run, run_output,
};
use skywalk_product::Channel;
use std::{
    path::{Path, PathBuf},
    process::Command,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The name a download has, such as `Skywalk-Pre-release-0.1.0-win-x64.exe`. The release
/// (`build/release.py`) expects exactly these.
pub(super) fn file_name(channel: Channel, system: &str) -> String {
    format!("{}-{VERSION}-{system}", channel.name().replace(' ', "-"))
}

/// Libraries the program opens by name at runtime, so its own headers don't name them: Debian's
/// package, then the file RPM looks for.
const OPENED: [(&str, &str); 4] = [
    ("libvulkan1", "libvulkan.so.1()(64bit)"),
    ("libegl1", "libEGL.so.1()(64bit)"),
    ("libwayland-client0", "libwayland-client.so.0()(64bit)"),
    ("libwayland-egl1", "libwayland-egl.so.1()(64bit)"),
];

/// What a desktop normally has already: hardware video, Wayland screen sharing, a place for the
/// installation's key, and one of the fonts the application can draw with.
const RECOMMENDED: [(&str, &str); 5] = [
    ("fonts-dejavu-core", "dejavu-sans-fonts"),
    ("libva2", "libva.so.2()(64bit)"),
    ("libva-drm2", "libva-drm.so.2()(64bit)"),
    ("xdg-desktop-portal", "xdg-desktop-portal"),
    ("gnome-keyring", "gnome-keyring"),
];

/// The DEB and RPM packages, from the prefix `desktop` stages in `prefix`.
pub(super) fn linux(
    prefix: &Path,
    channel: Channel,
    product: &Product,
) -> Result<Vec<PathBuf>, Error> {
    let stem = channel.stem();
    let output = prefix.parent().expect("the prefix is in the output folder");
    let work = output.join(format!("{stem}-packages"));
    remove(&work)?;
    let root = work.join("root");
    let own = root.join("usr/share").join(stem);
    create(&root.join("usr"))?;
    for folder in ["bin", "share"] {
        copy_tree(&prefix.join(folder), &root.join("usr").join(folder))?;
    }
    create(&own)?;
    for folder in ["licenses", "relink"] {
        copy_tree(&prefix.join(folder), &own.join(folder))?;
    }
    let doc = root.join("usr/share/doc").join(stem);
    create(&doc)?;
    write(&doc.join("copyright"), &copyright(product, stem))?;
    // The packages keep the modes, which follow the umask of whoever builds them.
    run(Command::new("chmod").args(["-R", "u=rwX,go=rX"]).arg(&root))?;

    let deb = output.join(file_name(channel, "linux-amd64.deb"));
    let rpm = output.join(file_name(channel, "linux-x86_64.rpm"));
    // Debian reads this folder as part of the package, so RPM's copy is made without it.
    build_rpm(&work, &root, &rpm, channel, product)?;
    build_deb(&work, &root, &deb, channel, product)?;
    remove(&work)?;
    Ok(vec![deb, rpm])
}

fn copyright(product: &Product, stem: &str) -> String {
    format!(
        "{}\nSource: {}\n\nCopyright (c) 2026 {}\n\nLicensed under the GNU Affero General Public \
         License, version 3 only.\nThe license, and those of the components it includes, are in\n\
         /usr/share/{stem}/licenses.\n",
        product.name_long, product.repository_url, product.publisher_name
    )
}

fn build_deb(
    work: &Path,
    root: &Path,
    deb: &Path,
    channel: Channel,
    product: &Product,
) -> Result<(), Error> {
    let stem = channel.stem();
    // dpkg-shlibdeps names the packages that hold the linked libraries, and the oldest version
    // of each that will do. It reads a source package's control file only for the name.
    create(&work.join("debian"))?;
    write(
        &work.join("debian/control"),
        &format!("Source: {stem}\n\nPackage: {stem}\nArchitecture: amd64\n"),
    )?;
    let linked = run_output(
        Command::new("dpkg-shlibdeps")
            .current_dir(work)
            .arg("-O")
            .arg(Path::new("root/usr/bin").join(stem)),
    )?;
    let linked = linked
        .trim()
        .strip_prefix("shlibs:Depends=")
        .ok_or(Error::Unsupported(
            "dpkg-shlibdeps named no linked libraries.",
        ))?;
    let size = run_output(Command::new("du").args(["-sk"]).arg(root))?;
    let size = size.split_whitespace().next().unwrap_or("0");
    let names = |list: &[(&'static str, &str)]| {
        let names: Vec<_> = list.iter().map(|&(deb, _)| deb).collect();
        names.join(", ")
    };
    let control = root.join("DEBIAN");
    create(&control)?;
    write(
        &control.join("control"),
        &format!(
            "Package: {stem}\nVersion: {VERSION}\nArchitecture: amd64\nMaintainer: {} <{}>\n\
             Installed-Size: {size}\nDepends: {linked}, {}\nRecommends: {}\nSection: net\n\
             Priority: optional\nHomepage: {}\nDescription: {}\n {}\n",
            product.publisher_name,
            product.support_email,
            names(&OPENED),
            names(&RECOMMENDED),
            product.repository_url,
            channel.name(),
            product.description,
        ),
    )?;
    run(Command::new("dpkg-deb")
        .args(["--root-owner-group", "-Zxz", "--build"])
        .arg(root)
        .arg(deb))?;
    remove(&control)
}

fn build_rpm(
    work: &Path,
    root: &Path,
    rpm: &Path,
    channel: Channel,
    product: &Product,
) -> Result<(), Error> {
    let spec = work.join("package.spec");
    write(&spec, &rpm_spec(channel, product))?;
    let define = |name: &str, path: &Path| format!("{name} {}", path.display());
    run(Command::new("rpmbuild")
        .args(["-bb", "--quiet", "--target", "x86_64"])
        .args(["--define", &define("_topdir", &work.join("rpm"))])
        .args(["--define", &define("staged", root)])
        .arg(&spec))?;
    let built = format!("{stem}-{VERSION}-1.x86_64.rpm", stem = channel.stem());
    copy(&work.join("rpm/RPMS/x86_64").join(built), rpm)
}

/// The program ships as it was built: RPM would otherwise strip it and split off its debug
/// information. The relink source is data, so its scripts add no requirements.
fn rpm_spec(channel: Channel, product: &Product) -> String {
    let stem = channel.stem();
    let id = channel.id();
    let tags = |tag: &str, list: &[(&str, &str)]| {
        list.iter()
            .map(|(_, rpm)| format!("{tag}: {rpm}\n"))
            .collect::<String>()
    };
    format!(
        "%global debug_package %{{nil}}\n\
         %global __os_install_post %{{nil}}\n\
         %global _build_id_links none\n\
         %global __requires_exclude_from ^/usr/share/.*$\n\
         %global __provides_exclude_from ^/usr/share/.*$\n\
         \n\
         Name: {stem}\n\
         Version: {VERSION}\n\
         Release: 1\n\
         Summary: {}\n\
         License: AGPL-3.0-only\n\
         Vendor: {}\n\
         URL: {}\n\
         {}{}\n\
         %description\n{}\n\n\
         %install\n\
         mkdir -p %{{buildroot}}\n\
         cp -a %{{staged}}/. %{{buildroot}}/\n\n\
         %files\n\
         %defattr(-,root,root,-)\n\
         /usr/bin/{stem}\n\
         /usr/share/{stem}\n\
         /usr/share/doc/{stem}\n\
         /usr/share/applications/{id}.desktop\n\
         /usr/share/icons/hicolor/*/apps/{stem}.*\n\
         /usr/share/mime/packages/{id}.xml\n",
        channel.name(),
        product.publisher_name,
        product.repository_url,
        tags("Requires", &OPENED),
        tags("Recommends", &RECOMMENDED),
        product.description,
    )
}

/// The Windows setup program, from the unpacked build in `folder`. It installs for the current
/// user, so it asks for no administrator rights.
pub(super) fn windows(
    root: &Path,
    folder: &Path,
    channel: Channel,
    product: &Product,
) -> Result<PathBuf, Error> {
    let output = folder.parent().expect("the build is in the output folder");
    let setup = output.join(file_name(channel, "win-x64.exe"));
    let script = output.join(format!("{}-setup.nsi", channel.stem()));
    // NSIS reads a script without a byte order mark in the computer's own code page.
    write(
        &script,
        &format!("\u{feff}{}", include_str!("../installer.nsi")),
    )?;
    let artwork = root.join("assets/windows");
    let build = product
        .platforms
        .win32
        .minimum_system_version
        .as_deref()
        .and_then(|version| version.rsplit('.').next())
        .ok_or(Error::Product("win32 names no minimum version".into()))?;
    let defines = [
        ("NAME", channel.name().to_owned()),
        ("STEM", channel.stem().to_owned()),
        ("ID", channel.id().to_owned()),
        ("VERSION", VERSION.to_owned()),
        ("PUBLISHER", product.publisher_name.clone()),
        ("URL", product.repository_url.clone()),
        ("EXTENSION", product.invitation.extension.clone()),
        ("MINIMUM_BUILD", build.to_owned()),
        ("SOURCE", folder.display().to_string()),
        ("SETUP", setup.display().to_string()),
        (
            "ICON",
            artwork
                .join(format!("{}.ico", channel.stem()))
                .display()
                .to_string(),
        ),
        (
            "SIDEBAR",
            artwork
                .join(format!("{}-setup.bmp", channel.stem()))
                .display()
                .to_string(),
        ),
    ];
    // `-` options are accepted on every system; `/` ones only on Windows.
    let mut makensis = Command::new("makensis");
    makensis.args(["-V2", "-WX", "-INPUTCHARSET", "UTF8"]);
    for (name, value) in defines {
        makensis.arg(format!("-D{name}={value}"));
    }
    run(makensis.arg(&script))?;
    std::fs::remove_file(&script).map_err(|source| Error::io(&script, source))?;
    Ok(setup)
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), Error> {
    run(Command::new("cp").arg("-R").arg(from).arg(to))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_channel_has_a_download_and_a_package_of_its_own() -> Result<(), Error> {
        let product = Product::read(&crate::workspace_root())?;
        for (channel, file, stem, id) in [
            (Channel::Stable, "Skywalk", "skywalk", "fr.sudosy.skywalk"),
            (
                Channel::PreRelease,
                "Skywalk-Pre-release",
                "skywalk-pre",
                "fr.sudosy.skywalk.pre",
            ),
        ] {
            assert_eq!(
                file_name(channel, "win-x64.exe"),
                format!("{file}-{VERSION}-win-x64.exe")
            );
            let spec = rpm_spec(channel, &product);
            assert!(spec.contains(&format!("\nName: {stem}\nVersion: {VERSION}\n")));
            let files = spec.split_once("%files\n").expect("the spec lists files").1;
            // Only paths that hold the channel's own name, so two channels never share a file.
            for path in files.lines().filter(|line| line.starts_with('/')) {
                assert!(
                    [format!("/{stem}"), format!("/{stem}.*")]
                        .iter()
                        .any(|end| path.ends_with(end.as_str()))
                        || path.contains(&format!("/{id}.")),
                    "{path} belongs to more than one channel"
                );
            }
        }
        Ok(())
    }
}
