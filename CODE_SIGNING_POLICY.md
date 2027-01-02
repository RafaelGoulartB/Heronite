# Code signing policy

> SignPath approval and activation are pending. Check the [release notes](https://github.com/RafaelGoulartB/Heronite/releases) for the signing status of a particular version.

## Signing provider

Heronite plans to use free code signing provided by [SignPath.io](https://signpath.io/), certificate by [SignPath Foundation](https://signpath.org/), subject to approval. The [Windows signing guide](packaging/windows/SIGNING.md) covers activation and verification.

Authenticode covers the Windows launcher, both helpers, the installer and its uninstaller in signed releases. The portable ZIP contains the signed programs. The updater verifies the download hashes with minisign independently of Authenticode.

## Team roles

**Authors:** Rafael Goulart — trusted to modify source code without additional review.

**Reviewers:** Rafael Goulart — reviews changes from non-committers, such as pull requests.

**Approvers:** Rafael Goulart — approves releases for signing.

## Privacy

Heronite's [privacy policy](PRIVACY.md) describes what data the application stores locally and the external services it may contact.
