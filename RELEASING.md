# Releasing Skywalk

Two applications are released from the same source. **Skywalk** is the stable one. **Skywalk
Pre-release** is for trying what comes next: it has its own icon, settings and paired computers,
and installs beside Skywalk. Either can be released at any time, and neither waits for the other.

## Make a release

1. Raise `version` under `[workspace.package]` in `Cargo.toml` and merge it to `main`.
2. Wait for `ci` to pass on `main`.
3. Under Actions on GitHub, run **pre-release** or **release** on `main`.

A pre-release needs a version newer than everything that is out. A stable release needs one newer
than the last stable release, so a pre-release that proved good comes out as stable at the same
version, without a change. The tags are `v0.2.0-pre` and `v0.2.0`; the workflow makes them.

## What the workflow does

`distribute.yml` runs these in order, and stops at the first that fails:

1. It checks the branch, its tests, the version and that the website can be deployed.
2. It builds, installs and removes each file people download. The Mac application is signed and
   notarized. The Windows and Linux files are not signed.
3. It publishes the files and `SHA256SUMS` on GitHub, all at once.
4. It builds the website from the published releases and puts it online.

To correct a page without a release, run **website** on `main`. Merging never changes the site.
`python3 website/build.py --sample` builds it into `target/website` to look at.

## Settings on GitHub

- Pages, with GitHub Actions as its source. A custom domain set there becomes the site's address.
- The secrets `DEVELOPER_ID_CERT_P12`, `DEVELOPER_ID_CERT_PASSWORD`, `APPLE_ASC_KEY_P8`,
  `APPLE_ASC_KEY_ID` and `APPLE_ASC_ISSUER_ID`, from the organization or the repository.
