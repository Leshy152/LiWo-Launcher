# Code signing policy

The maintainer is [Leshy152](https://github.com/Leshy152), responsible for authorship, review and release approval. External contributions require maintainer review. Signing requires multi-factor authentication for repository and signing access and explicit human approval of each release. Do not expose credentials in CI or sign third-party software.

We are applying for free code signing through SignPath.io with a certificate issued to SignPath Foundation. Approval is pending. No existing download is represented as signed by the Foundation. If approved, only Windows artifacts built from the reviewed public source through a verifiable build will be eligible. Existing downloadable game mods are outside the signing request.

Ed25519 verification of LiWo update metadata and game catalogs is separate from Windows Authenticode. A Microsoft Store release requires separate certification.
