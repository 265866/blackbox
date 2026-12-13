use std::fs::File;
use std::io;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, ensure};
use rustls::crypto::aws_lc_rs;
use semver::Version;
use serde_json::Value;
use sigstore_verify::trust_root::{SigstoreInstance, TrustedRoot};
use sigstore_verify::types::{Bundle, Sha256Hash, SignatureContent, Statement};
use sigstore_verify::{VerificationPolicy, Verifier};
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

const LATEST: &str = "https://api.github.com/repos/265866/blackbox/releases/latest";
const DOWNLOADS: &str = "https://github.com/265866/blackbox/releases/download";
const WORKFLOW: &str =
    "https://github.com/265866/blackbox/.github/workflows/release.yml@refs/heads/main";

fn agent(timeout: Duration) -> Agent {
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .root_certs(RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(Arc::new(aws_lc_rs::default_provider()))
        .build();
    Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .user_agent(concat!("blackbox/", env!("CARGO_PKG_VERSION")))
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(timeout))
        .build()
        .new_agent()
}

pub(super) fn latest() -> anyhow::Result<Version> {
    use anyhow::Context as _;

    let mut response = agent(Duration::from_secs(30))
        .get(LATEST)
        .call()
        .context("asking GitHub for the latest blackbox release")?;
    let data = response
        .body_mut()
        .with_config()
        .limit(1024 * 1024)
        .read_to_vec()?;
    parse(&serde_json::from_slice(&data)?)
}

fn parse(release: &Value) -> anyhow::Result<Version> {
    use anyhow::Context as _;

    ensure!(
        release["draft"] == false && release["prerelease"] == false,
        "GitHub did not return a published, stable release"
    );
    let tag = release["tag_name"]
        .as_str()
        .and_then(|value| value.strip_prefix('v'))
        .context("expected a v-prefixed GitHub release tag")?;
    let version = Version::parse(tag)?;
    ensure!(
        version.pre.is_empty() && version.build.is_empty(),
        "expected a stable release tag"
    );
    Ok(version)
}

fn installer(version: &Version) -> String {
    format!("blackbox-{version}-x64-setup.exe")
}

/// Downloads from the release tag, ignoring any URLs in the API response.
pub(super) fn download(version: &Version, file: &mut File) -> anyhow::Result<String> {
    let client = agent(Duration::from_secs(180));
    let url = |name: &str| format!("{DOWNLOADS}/v{version}/{name}");
    let attestation = client
        .get(&url("attestation.json"))
        .call()?
        .body_mut()
        .with_config()
        .limit(1024 * 1024)
        .read_to_string()?;
    let mut response = client.get(&url(&installer(version))).call()?;
    let mut body = response
        .body_mut()
        .with_config()
        .limit(128 * 1024 * 1024)
        .reader();
    io::copy(&mut body, file)?;
    Ok(attestation)
}

/// The digest alone also matches the portable archive or a previously attested installer.
/// Bind it to the requested file name, repository identity and exact release workflow.
pub(super) fn verify(
    version: &Version,
    attestation: &str,
    digest: &Sha256Hash,
) -> anyhow::Result<()> {
    use anyhow::Context as _;

    let bundle = Bundle::from_json(attestation).context("reading the attestation")?;
    let root = TrustedRoot::from_embedded(SigstoreInstance::PublicGood)?;
    let policy = VerificationPolicy::new(WORKFLOW, "https://token.actions.githubusercontent.com");
    let result = Verifier::new(&root)?
        .verify(*digest, &bundle, &policy)
        .context("checking the release workflow signature")?;
    ensure!(
        result.tlog_verified(),
        "missing Sigstore transparency log entry"
    );
    let claims = &result
        .certificate()
        .context("missing signing certificate")?
        .ci_claims;
    ensure!(
        claims.source_repository_uri.as_deref() == Some("https://github.com/265866/blackbox")
            && claims.source_repository_identifier.as_deref() == Some("1491938069")
            && claims.runner_environment.as_deref() == Some("github-hosted"),
        "the installer did not come from blackbox on a GitHub-hosted runner"
    );
    let SignatureContent::DsseEnvelope(envelope) = &bundle.content else {
        bail!("the attestation holds no file statement");
    };
    let statement: Statement = serde_json::from_slice(envelope.payload.as_bytes())?;
    let name = installer(version);
    ensure!(
        statement
            .subject
            .iter()
            .any(|subject| subject.name == name && subject.digest.sha256.as_ref() == Some(digest)),
        "the attestation does not name {name} with this content"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unstable_and_nonstandard_tags() {
        let mut release =
            serde_json::json!({"draft": false, "prerelease": false, "tag_name": "v0.4.0"});
        assert_eq!(parse(&release).unwrap(), Version::new(0, 4, 0));
        for tag in [
            "nightly",
            "0.4.0",
            "v0.4.0-rc.1",
            "v0.4.0+1",
            "v0.4.0/setup",
        ] {
            release["tag_name"] = Value::from(tag);
            assert!(parse(&release).is_err(), "invalid tag {tag}");
        }
        release["tag_name"] = Value::from("v0.4.0");
        release["prerelease"] = Value::from(true);
        assert!(parse(&release).is_err(), "not published as stable");
    }

    /// Public build provenance from github.com/265866/blackbox/releases/tag/v0.3.0.
    /// The digests are of the setup EXE and portable ZIP in that release.
    #[test]
    fn accepts_only_the_attested_setup_for_the_requested_version() {
        let bundle = include_str!("v0.3.0.sigstore.json");
        let version = Version::new(0, 3, 0);
        let digest = Sha256Hash::from_hex(
            "2fe5ea37c4ebdd7dd27c5e0d5f5efe193b70ed36a0785955ef6c2957061279e2",
        )
        .unwrap();
        let zip = Sha256Hash::from_hex(
            "95e178c308b65c7f5b086eaf1e2724ee8935a463e6c9b171a3db68046ff5c55a",
        )
        .unwrap();
        verify(&version, bundle, &digest).unwrap();
        assert!(
            verify(&Version::new(0, 4, 0), bundle, &digest).is_err(),
            "refuse a replay under a newer tag"
        );
        assert!(
            verify(&version, bundle, &zip).is_err(),
            "refuse another attested artifact"
        );
        let changed = Sha256Hash::from_hex(&"0".repeat(64)).unwrap();
        assert!(
            verify(&version, bundle, &changed).is_err(),
            "refuse a changed digest"
        );
        let tampered = bundle.replacen("\"sig\":\"M", "\"sig\":\"N", 1);
        assert_ne!(tampered, bundle, "the signature changed");
        assert!(
            verify(&version, &tampered, &digest).is_err(),
            "refuse a changed signature"
        );
    }
}
