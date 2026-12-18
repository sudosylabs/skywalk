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
    let [target] = product.platforms.win32.targets.as_slice() else {
        return Err(Error::Product("expected one Windows target".into()));
    };
    let target = &target.rust_target;
    let program = distribution::program(root, target, channel)?;
    let folder = root.join("target/bundle/windows").join(channel.stem());
    remove(&folder)?;
    create(&folder)?;
    windows(&folder, &program, channel)?;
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
