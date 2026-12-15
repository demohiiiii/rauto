use rneter::session::ConnectionSecurityOptions;

pub use crate::domain::connection::SshSecurityProfile;

pub fn connection_security_options(profile: SshSecurityProfile) -> ConnectionSecurityOptions {
    match profile {
        SshSecurityProfile::Secure => ConnectionSecurityOptions::secure_default(),
        SshSecurityProfile::Balanced => ConnectionSecurityOptions::balanced(),
        SshSecurityProfile::LegacyCompatible => ConnectionSecurityOptions::legacy_compatible(),
        #[cfg(test)]
        SshSecurityProfile::TestNoCheck => rneter::testkit::fake_device_security_options(),
    }
}
