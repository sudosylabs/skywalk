// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Unpacked desktop builds. Staging never installs or registers a file handler.

use crate::{
    Error,
    distribution::{self, copy, create, remove, write},
    product::Product,
};
use skywalk_product::Channel;
use std::path::{Path, PathBuf};

fn parse(mut args: impl Iterator<Item = String>) -> Result<Channel, Error> {
    match (args.next().as_deref(), args.next()) {
        (None, None) => Ok(Channel::Stable),
        (Some("--pre"), None) => Ok(Channel::PreRelease),
        (Some("--dev"), None) => Ok(Channel::Dev),
        _ => Err(Error::Usage(
            "choose either --pre or --dev, or omit both for release".into(),
        )),
    }
}

pub(super) fn bundle(
    root: &Path,
    product: &Product,
    args: impl Iterator<Item = String>,
) -> Result<Vec<PathBuf>, Error> {
    let channel = parse(args)?;
    let (platform, dir) = if cfg!(target_os = "linux") {
        (&product.platforms.linux, "linux")
    } else {
        (&product.platforms.win32, "windows")
    };
    let [target] = platform.targets.as_slice() else {
        return Err(Error::Product("expected one desktop target".into()));
    };
    let target = &target.rust_target;
    let program = distribution::program(root, target, channel)?;
    let folder = root.join("target/bundle").join(dir).join(channel.stem());
    remove(&folder)?;
    create(&folder)?;
    if cfg!(target_os = "linux") {
        linux(root, &folder, &program, channel, product)?;
    } else {
        windows(&folder, &program, channel)?;
    }
    distribution::copy_notices(root, &folder.join("licenses"), channel, target)?;
    crate::relink::copy_sources(root, &folder.join("relink/source"))?;
    Ok(vec![folder])
}

fn windows(folder: &Path, program: &Path, channel: Channel) -> Result<(), Error> {
    let filename = format!("{}.exe", channel.stem());
    copy(program, &folder.join(&filename))?;
    let registration = include_str!("../register-invitation.ps1")
        .replace("{filename}", &filename)
        .replace("{identifier}", channel.id())
        .replace("{name}", channel.name());
    write(&folder.join("Register-Invitation.ps1"), &registration)
}

/// A relocatable prefix. The launcher uses PATH, so bin and share can be
/// installed together under a system prefix or the user's local prefix.
fn linux(
    root: &Path,
    folder: &Path,
    program: &Path,
    channel: Channel,
    product: &Product,
) -> Result<(), Error> {
    let id = channel.id();
    let name = channel.name();
    let stem = channel.stem();
    let invitation = &product.invitation;
    let mime = &invitation.mime_type;
    let share = folder.join("share");
    let applications = share.join("applications");
    let packages = share.join("mime/packages");
    let theme = share.join("icons/hicolor");
    for path in [
        folder.join("bin"),
        applications.clone(),
        packages.clone(),
        theme.join("scalable/apps"),
    ] {
        create(&path)?;
    }
    copy(program, &folder.join("bin").join(stem))?;
    copy(
        &root.join(format!("assets/desktop/{stem}.svg")),
        &theme.join(format!("scalable/apps/{stem}.svg")),
    )?;
    for size in [16, 24, 32, 48, 64, 96, 128, 256, 512] {
        let directory = format!("{size}x{size}");
        let apps = theme.join(&directory).join("apps");
        create(&apps)?;
        let file = format!("{stem}.png");
        copy(
            &root.join("assets/linux").join(directory).join(&file),
            &apps.join(file),
        )?;
    }
    write(
        &applications.join(format!("{id}.desktop")),
        &format!(
            "[Desktop Entry]\nType=Application\nName={name}\nExec={stem} %f\nIcon={stem}\nStartupWMClass={id}\nTerminal=false\nCategories=Network;RemoteAccess;\nMimeType={mime};\n"
        ),
    )?;
    // Separate filenames let each build be uninstalled independently.
    write(
        &packages.join(format!("{id}.xml")),
        &format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<mime-info xmlns="http://www.freedesktop.org/standards/shared-mime-info">
  <mime-type type="{mime}">
    <comment>{}</comment>
    <glob pattern="*.{}"/>
  </mime-type>
</mime-info>
"#,
            invitation.name, invitation.extension
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambiguous_builds_are_refused_before_staging() {
        for args in [["--dev", "--pre"], ["--pre", "--dev"], ["--dev", "--dev"]] {
            assert!(parse(args.into_iter().map(str::to_owned)).is_err());
        }
    }

    #[test]
    fn channels_have_distinct_launchers_and_open_the_same_invitation_type() -> Result<(), Error> {
        let root = crate::workspace_root();
        let product = Product::read(&root)?;
        let temp = std::env::temp_dir().join(format!("skywalk-launchers-{}", std::process::id()));
        let fixture = root.join("Cargo.toml");
        for (c, id, file) in [
            (Channel::Stable, "fr.sudosy.skywalk", "skywalk"),
            (Channel::PreRelease, "fr.sudosy.skywalk.pre", "skywalk-pre"),
            (Channel::Dev, "fr.sudosy.skywalk.dev", "skywalk-dev"),
        ] {
            let dir = temp.join(file);
            linux(&root, &dir, &fixture, c, &product)?;
            let desktop =
                std::fs::read_to_string(dir.join(format!("share/applications/{id}.desktop")))
                    .unwrap();
            assert!(desktop.contains(&format!(
                "Exec={file} %f\nIcon={file}\nStartupWMClass={id}\n"
            )));
            assert!(desktop.contains("MimeType=application/x-skywalk-invitation;"));
            assert!(dir.join("bin").join(file).is_file());
            let xml =
                std::fs::read_to_string(dir.join(format!("share/mime/packages/{id}.xml"))).unwrap();
            assert!(xml.contains("*.skywalk"));
            windows(&dir, &fixture, c)?;
            let script = std::fs::read_to_string(dir.join("Register-Invitation.ps1")).unwrap();
            assert!(script.contains(&format!("{id}.invitation")));
            assert!(script.contains(&format!("{file}.exe")));
        }
        remove(&temp)
    }
}
