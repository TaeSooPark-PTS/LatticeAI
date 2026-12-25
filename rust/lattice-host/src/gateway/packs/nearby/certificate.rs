//! The certificate of the nearby address: an authority of this installation that is only valid
//! for this computer's own name and for addresses of private networks.

use std::io::Write;
use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rcgen::{
    date_time_ymd, BasicConstraints, CertificateParams, CidrSubnet, DistinguishedName, DnType,
    ExtendedKeyUsagePurpose, GeneralSubtree, IsCa, Issuer, KeyPair, KeyUsagePurpose,
    NameConstraints, SanType, PKCS_ECDSA_P256_SHA256,
};
use sha2::{Digest, Sha256};
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use tokio_rustls::rustls::{crypto, version, ServerConfig};

const DAY: u64 = 86_400;
const AUTHORITY_DAYS: u64 = 730;
const RENEWED_BEFORE_DAYS: u64 = 60;
const LEAF_DAYS: u64 = 30;
const PRIVATE: [([u8; 4], u8); 4] = [
    ([10, 0, 0, 0], 8),
    ([172, 16, 0, 0], 12),
    ([192, 168, 0, 0], 16),
    ([169, 254, 0, 0], 16),
];

fn told(error: impl std::fmt::Display) -> std::io::Error {
    std::io::Error::other(error.to_string())
}

/// Whether an address can be on the owner's own network.
pub fn is_private(address: Ipv4Addr) -> bool {
    address.is_private() || address.is_link_local()
}

/// The authority that the owner puts on their other devices once.
pub struct Authority {
    key: KeyPair,
    certificate: CertificateDer<'static>,
    params: CertificateParams,
}

/// Year, month and day of a day since 1970.
fn date(days: u64) -> (i32, u8, u8) {
    let shifted = days + 719_468;
    let era = shifted / 146_097;
    let of_era = shifted % 146_097;
    let year_of_era = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * of_year + 2) / 153;
    let day = of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = if month_from_march < 10 {
        month_from_march + 3
    } else {
        month_from_march - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    (
        i32::try_from(year).unwrap_or(i32::MAX),
        u8::try_from(month).unwrap_or(1),
        u8::try_from(day).unwrap_or(1),
    )
}

fn valid(params: &mut CertificateParams, from: u64, until: u64) {
    let (year, month, day) = date(from);
    params.not_before = date_time_ymd(year, month, day);
    let (year, month, day) = date(until);
    params.not_after = date_time_ymd(year, month, day);
}

fn authority_params(name: &str, from: u64) -> CertificateParams {
    let mut params = CertificateParams::default();
    let mut subject = DistinguishedName::new();
    subject.push(DnType::CommonName, format!("Lattice nearby pages ({name})"));
    params.distinguished_name = subject;
    params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    let networks =
        PRIVATE.map(|(net, bits)| GeneralSubtree::IpAddress(CidrSubnet::from_v4_prefix(net, bits)));
    let own = GeneralSubtree::DnsName(name.into());
    params.name_constraints = Some(NameConstraints {
        permitted_subtrees: std::iter::once(own).chain(networks).collect(),
        excluded_subtrees: Vec::new(),
    });
    valid(&mut params, from, from + AUTHORITY_DAYS);
    params
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

impl Authority {
    /// The authority kept in `folder`, or a new one when there is none for `name` or it ends soon.
    pub fn load_or_create(folder: &Path, name: &str, now: Duration) -> std::io::Result<Self> {
        let today = now.as_secs() / DAY;
        let (key_file, about_file) = (folder.join("authority.key"), folder.join("authority.txt"));
        let certificate_file = folder.join("authority.crt");
        let about = std::fs::read_to_string(&about_file).unwrap_or_default();
        let made = about
            .split_once(' ')
            .filter(|(_, kept)| kept.trim() == name)
            .and_then(|(day, _)| day.parse::<u64>().ok())
            .filter(|day| *day <= today && today < day + AUTHORITY_DAYS - RENEWED_BEFORE_DAYS);
        if let Some(day) = made {
            let key = std::fs::read(&key_file).and_then(|kept| {
                KeyPair::from_pkcs8_der_and_sign_algo(
                    &PrivatePkcs8KeyDer::from(kept),
                    &PKCS_ECDSA_P256_SHA256,
                )
                .map_err(told)
            });
            let certificate = std::fs::read(&certificate_file);
            if let (Ok(key), Ok(certificate)) = (key, certificate) {
                return Ok(Self {
                    key,
                    certificate: CertificateDer::from(certificate),
                    params: authority_params(name, day),
                });
            }
        }
        std::fs::create_dir_all(folder)?;
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(told)?;
        let params = authority_params(name, today);
        let certificate = params.self_signed(&key).map_err(told)?.der().clone();
        write_private(&key_file, &key.serialize_der())?;
        write_private(&certificate_file, &certificate)?;
        write_private(&about_file, format!("{today} {name}").as_bytes())?;
        Ok(Self {
            key,
            certificate,
            params,
        })
    }

    pub fn der(&self) -> &[u8] {
        &self.certificate
    }

    /// Checksum that the owner compares on the other device.
    pub fn fingerprint(&self) -> String {
        let digest = Sha256::digest(&self.certificate);
        let pairs: Vec<String> = digest.iter().map(|byte| format!("{byte:02X}")).collect();
        pairs.join(":")
    }

    /// A server certificate with a key of its own that is never written down.
    pub fn server(
        &self,
        name: &str,
        address: Ipv4Addr,
        now: Duration,
    ) -> std::io::Result<Arc<ServerConfig>> {
        let today = now.as_secs() / DAY;
        let mut params = CertificateParams::new(vec![name.to_owned()]).map_err(told)?;
        params.distinguished_name = DistinguishedName::new();
        params.distinguished_name.push(DnType::CommonName, name);
        if is_private(address) {
            let address = SanType::IpAddress(address.into());
            params.subject_alt_names.push(address);
        }
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.use_authority_key_identifier_extension = true;
        valid(&mut params, today, today + LEAF_DAYS);
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(told)?;
        let issuer = Issuer::from_params(&self.params, &self.key);
        let leaf = params.signed_by(&key, &issuer).map_err(told)?;
        let private = PrivatePkcs8KeyDer::from(key.serialize_der());
        let mut config =
            ServerConfig::builder_with_provider(Arc::new(crypto::ring::default_provider()))
                .with_protocol_versions(&[&version::TLS13, &version::TLS12])
                .map_err(told)?
                .with_no_client_auth()
                .with_single_cert(vec![leaf.der().clone()], private.into())
                .map_err(told)?;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Arc::new(config))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_become_dates() {
        assert_eq!(date(0), (1970, 1, 1));
        assert_eq!(date(11_016), (2000, 2, 29));
        assert_eq!(date(20_811), (2026, 12, 24));
    }

    #[test]
    fn an_authority_is_kept_until_it_ends_soon_or_the_name_changes() {
        let folder = tempfile::tempdir().unwrap();
        let on = |name: &str, day: u64| {
            Authority::load_or_create(folder.path(), name, Duration::from_secs(day * DAY))
                .unwrap()
                .fingerprint()
        };
        let first = on("desk.local", 20_812);
        let kept = std::fs::read(folder.path().join("authority.key")).unwrap();
        let kept = PrivatePkcs8KeyDer::from(kept);
        KeyPair::from_pkcs8_der_and_sign_algo(&kept, &PKCS_ECDSA_P256_SHA256).unwrap();
        assert_eq!(on("desk.local", 20_900), first);
        assert_ne!(on("other.local", 20_900), first);
        let other = on("other.local", 20_900);
        assert_ne!(on("other.local", 20_900 + AUTHORITY_DAYS), other);
    }
}
