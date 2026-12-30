use crate::config::connection_store::{self, SavedConnection};
use crate::config::linux_shell::LinuxShellFlavor;
use crate::config::ssh_security::SshSecurityProfile;
use crate::domain::device::DeviceEncoding;
use anyhow::{Context, Result, anyhow};
use calamine::{Data, Reader, open_workbook_auto_from_rs};
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
#[cfg(feature = "cli")]
use std::path::Path;

mod parsing;
use self::parsing::{ImportFormat, detect_format, parse_csv, parse_excel};

pub use crate::domain::connection::{ConnectionImportFailure, ConnectionImportReport};

#[derive(Debug, Clone)]
struct ImportedConnectionRow {
    row: usize,
    name: String,
    credential_name: Option<String>,
    connection: SavedConnection,
    output_encoding: Option<DeviceEncoding>,
}

#[derive(Debug, Default)]
struct ParsedRows {
    rows: Vec<ImportedConnectionRow>,
    failures: Vec<ConnectionImportFailure>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ColumnKey {
    Name,
    Host,
    Credential,
    Port,
    ConnectTimeoutSecs,
    DeviceModel,
    SerialNumber,
    SoftwareVersion,
    SshSecurity,
    LinuxShellFlavor,
    OutputEncoding,
    DeviceProfile,
}

#[cfg(feature = "server")]
pub(crate) fn csv_template(language: &str) -> (&'static str, &'static str) {
    let language = language.trim();
    if language.eq_ignore_ascii_case("zh") || language.eq_ignore_ascii_case("zh-cn") {
        (
            "rauto-connection-import-template-zh.csv",
            "\u{feff}连接名,主机地址,设备凭证,端口,连接超时秒,设备型号,序列号,软件版本,SSH安全级别,Linux Shell,设备模板\n",
        )
    } else {
        (
            "rauto-connection-import-template-en.csv",
            "name,host,credential,port,connect_timeout_secs,device_model,serial_number,software_version,ssh_security,linux_shell_flavor,output_encoding,device_profile\n",
        )
    }
}

#[cfg(feature = "cli")]
pub async fn import_connections_from_path(path: &Path) -> Result<ConnectionImportReport> {
    let bytes = tokio::fs::read(path)
        .await
        .with_context(|| format!("failed to read import file '{}'", path.display()))?;
    let file_name = path
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| anyhow!("import file name is invalid"))?;
    import_connections_from_bytes(file_name, &bytes).await
}

pub async fn import_connections_from_bytes(
    file_name: &str,
    bytes: &[u8],
) -> Result<ConnectionImportReport> {
    let parsed = match detect_format(file_name)? {
        ImportFormat::Csv => parse_csv(file_name, bytes)?,
        ImportFormat::Excel => parse_excel(file_name, bytes)?,
    };
    Ok(apply_import_rows(file_name, parsed).await)
}

async fn apply_import_rows(file_name: &str, parsed: ParsedRows) -> ConnectionImportReport {
    let total_rows = parsed.rows.len() + parsed.failures.len();
    let mut created = 0usize;
    let mut updated = 0usize;
    let mut failures = parsed.failures;
    let mut seen_names = HashSet::new();

    for mut row in parsed.rows {
        let result = async {
            let mut write = connection_store::ConnectionWrite::begin(&row.name)
                .await
                .map_err(|_| "Unable to read saved connection".to_string())?;
            if let Some(name) = &row.credential_name {
                row.connection.credential_id =
                    Some(write.credential_id(name).await.map_err(|error| {
                        if error.is::<crate::config::device_credential_store::UnknownCredential>() {
                            format!("row {} references an unknown credential", row.row)
                        } else {
                            "Unable to read device credential".to_string()
                        }
                    })?);
            }
            if !seen_names.insert(row.name.clone()) {
                return Err(format!(
                    "row {} resolves to duplicated connection name '{}'",
                    row.row, row.name
                ));
            }
            let existing = write.previous();
            let was_present = existing.is_some();
            let merged = merge_with_existing(existing, row.connection, row.output_encoding);
            if merged
                .host
                .as_deref()
                .is_none_or(|host| host.trim().is_empty())
            {
                return Err("host is required for new connections or must already exist".into());
            }
            if merged.credential_id.is_none() {
                return Err("credential is required for imported connections".into());
            }
            write
                .save(&row.name, merged)
                .await
                .map_err(|_| "Unable to persist saved connection".to_string())?;
            Ok(was_present)
        }
        .await;
        match result {
            Ok(true) => updated += 1,
            Ok(false) => created += 1,
            Err(message) => failures.push(ConnectionImportFailure {
                row: row.row,
                name: Some(row.name),
                message,
            }),
        }
    }

    ConnectionImportReport {
        file_name: file_name.to_string(),
        total_rows,
        imported: created + updated,
        created,
        updated,
        failed: failures.len(),
        failures,
    }
}

fn merge_with_existing(
    existing: Option<&SavedConnection>,
    incoming: SavedConnection,
    output_encoding: Option<DeviceEncoding>,
) -> SavedConnection {
    SavedConnection {
        credential_id: incoming
            .credential_id
            .or_else(|| existing.and_then(|item| item.credential_id.clone())),
        host: incoming
            .host
            .or_else(|| existing.and_then(|item| item.host.clone())),
        port: incoming
            .port
            .or_else(|| existing.and_then(|item| item.port)),
        connect_timeout_secs: incoming
            .connect_timeout_secs
            .or_else(|| existing.and_then(|item| item.connect_timeout_secs)),
        device_model: incoming
            .device_model
            .or_else(|| existing.and_then(|item| item.device_model.clone())),
        software_version: incoming
            .software_version
            .or_else(|| existing.and_then(|item| item.software_version.clone())),
        serial_number: incoming
            .serial_number
            .or_else(|| existing.and_then(|item| item.serial_number.clone())),
        ssh_security: incoming
            .ssh_security
            .or_else(|| existing.and_then(|item| item.ssh_security)),
        linux_shell_flavor: incoming
            .linux_shell_flavor
            .or_else(|| existing.and_then(|item| item.linux_shell_flavor)),
        output_encoding: output_encoding
            .or_else(|| existing.map(|item| item.output_encoding))
            .unwrap_or_default(),
        device_profile: incoming
            .device_profile
            .or_else(|| existing.and_then(|item| item.device_profile.clone())),
        enabled: incoming.enabled,
        labels: if incoming.labels.is_empty() {
            existing.map(|item| item.labels.clone()).unwrap_or_default()
        } else {
            incoming.labels
        },
        vars: if incoming.vars.is_object()
            && incoming.vars.as_object().is_none_or(|map| map.is_empty())
        {
            existing
                .map(|item| item.vars.clone())
                .unwrap_or_else(|| serde_json::json!({}))
        } else {
            incoming.vars
        },
        groups: if incoming.groups.is_empty() {
            existing.map(|item| item.groups.clone()).unwrap_or_default()
        } else {
            incoming.groups
        },
    }
}

#[cfg(test)]
mod tests {
    use super::parsing::{build_header_mapping, derive_connection_name, parse_row};
    use super::{ColumnKey, merge_with_existing};
    use crate::config::connection_store::SavedConnection;
    use crate::config::ssh_security::SshSecurityProfile;
    use crate::domain::device::DeviceEncoding;
    use std::collections::HashMap;

    #[test]
    fn header_aliases_are_recognized() {
        let mapping = build_header_mapping(&[
            "设备名".to_string(),
            "IP地址".to_string(),
            "设备凭证".to_string(),
        ])
        .expect("headers should be recognized");
        assert_eq!(mapping.get(&0), Some(&ColumnKey::Name));
        assert_eq!(mapping.get(&1), Some(&ColumnKey::Host));
        assert_eq!(mapping.get(&2), Some(&ColumnKey::Credential));
    }

    #[tokio::test]
    async fn import_resolves_credentials_and_keeps_failures_local_to_each_row() -> anyhow::Result<()>
    {
        use crate::infrastructure::db;
        let root = tempfile::tempdir()?;
        let path = root.path().join("rauto.db");
        let _guard = db::override_test_db_path(path.clone());
        db::init().await?;
        sqlx::raw_sql("INSERT INTO device_credentials(id,name,username,password_ref,created_at_ms,updated_at_ms)
            VALUES ('credential-1','network-admin','user','fixture',1,1);
            INSERT INTO connections(name,host,credential_id,labels_json,created_at_ms,updated_at_ms)
            VALUES ('old','192.0.2.1','credential-1','[\"lab\"]',1,1),('broken','192.0.2.2',NULL,'invalid',1,1);
            CREATE TRIGGER fail_row BEFORE INSERT ON connections WHEN NEW.name='fail'
            BEGIN SELECT RAISE(ABORT,'private-detail'); END;")
            .execute(db::pool()).await?;
        let report = super::import_connections_from_bytes("devices.csv",
            b"name,host,credential\nedge,192.0.2.3,missing\nedge,192.0.2.4, network-admin \nedge.toml,192.0.2.5,network-admin\nfail,192.0.2.6,network-admin\nbroken,192.0.2.7,network-admin\nold,192.0.2.8,\n").await?;
        assert_eq!(
            (
                report.total_rows,
                report.imported,
                report.created,
                report.updated,
                report.failed
            ),
            (6, 2, 1, 1, 4)
        );
        assert!(
            report.failures[0]
                .message
                .contains("row 2 references an unknown credential")
        );
        assert!(
            report.failures[1]
                .message
                .contains("duplicated connection name")
        );
        assert!(!serde_json::to_string(&report)?.contains("private-detail"));
        let edge = db::connection_store::connection_record("edge")
            .await?
            .unwrap();
        assert_eq!(edge.data.credential_id.as_deref(), Some("credential-1"));
        assert_eq!(edge.data.host.as_deref(), Some("192.0.2.4"));
        let old = db::connection_store::connection_record("old")
            .await?
            .unwrap();
        assert_eq!(old.data.labels, ["lab"]);
        assert_eq!(old.data.credential_id.as_deref(), Some("credential-1"));
        let host: String = sqlx::query_scalar("SELECT host FROM connections WHERE name='broken'")
            .fetch_one(db::pool())
            .await?;
        assert_eq!(host, "192.0.2.2");
        db::close_test_db(&path).await;
        Ok(())
    }

    #[test]
    fn connection_timeout_header_and_value_are_parsed() {
        let mapping =
            build_header_mapping(&["host".to_string(), "connect_timeout_secs".to_string()])
                .expect("headers should be recognized");
        assert_eq!(mapping.get(&1), Some(&ColumnKey::ConnectTimeoutSecs));

        let row = parse_row(2, &mapping, &["10.0.0.2".to_string(), "45".to_string()])
            .expect("row parses")
            .expect("row exists");
        assert_eq!(row.connection.connect_timeout_secs, Some(45));
    }

    #[test]
    fn output_encoding_header_and_value_are_parsed() {
        let mapping = build_header_mapping(&["host".to_string(), "output_encoding".to_string()])
            .expect("headers should be recognized");
        assert_eq!(mapping.get(&1), Some(&ColumnKey::OutputEncoding));

        let row = parse_row(2, &mapping, &["10.0.0.2".to_string(), "gbk".to_string()])
            .expect("row parses")
            .expect("row exists");

        assert_eq!(row.output_encoding, Some(DeviceEncoding::Gbk));
    }

    #[test]
    #[cfg(feature = "server")]
    fn downloadable_templates_import_serial_numbers_in_both_languages() {
        for (language, row) in [
            (
                "en",
                "edge,192.0.2.1,lab,22,30,C9300,001234,17.9.4,balanced,,,cisco_ios",
            ),
            (
                " zh-CN ",
                "edge,192.0.2.1,lab,22,30,C9300,001234,17.9.4,balanced,,cisco_ios",
            ),
        ] {
            let (filename, header) = super::csv_template(language);
            let parsed = super::parse_csv(filename, format!("{header}{row}\n").as_bytes()).unwrap();
            assert!(parsed.failures.is_empty());
            let connection = &parsed.rows[0].connection;
            assert_eq!(connection.serial_number.as_deref(), Some("001234"));
            assert_eq!(connection.software_version.as_deref(), Some("17.9.4"));
            assert_eq!(connection.device_profile.as_deref(), Some("cisco_ios"));
        }
    }

    #[test]
    fn device_fact_headers_and_values_are_parsed() {
        let mapping = build_header_mapping(&[
            "host".to_string(),
            "device_model".to_string(),
            "software_version".to_string(),
        ])
        .expect("headers should be recognized");
        assert_eq!(mapping.get(&1), Some(&ColumnKey::DeviceModel));
        assert_eq!(mapping.get(&2), Some(&ColumnKey::SoftwareVersion));

        let row = parse_row(
            2,
            &mapping,
            &[
                "10.0.0.2".to_string(),
                "WS-C2960X-48FPS-L".to_string(),
                "15.2(7)E10".to_string(),
            ],
        )
        .expect("row parses")
        .expect("row exists");
        assert_eq!(
            row.connection.device_model.as_deref(),
            Some("WS-C2960X-48FPS-L")
        );
        assert_eq!(
            row.connection.software_version.as_deref(),
            Some("15.2(7)E10")
        );
    }

    #[test]
    fn import_rejects_zero_ports_but_allows_missing_ports() -> anyhow::Result<()> {
        let parsed = super::parse_csv(
            "devices.csv",
            b"name,port\nwrong,0\nmissing,\nvalid,65535\n",
        )?;
        assert_eq!(parsed.failures.len(), 1);
        assert_eq!(parsed.failures[0].row, 2);
        assert!(parsed.failures[0].message.contains("invalid port"));
        assert_eq!(parsed.rows.len(), 2);
        assert_eq!(parsed.rows[0].connection.port, None);
        assert_eq!(parsed.rows[1].connection.port, Some(u16::MAX));
        Ok(())
    }

    #[test]
    fn zero_connection_timeout_is_rejected() {
        let mapping =
            build_header_mapping(&["host".to_string(), "connect_timeout_secs".to_string()])
                .expect("headers should be recognized");
        let error = parse_row(2, &mapping, &["10.0.0.3".to_string(), "0".to_string()])
            .expect_err("zero timeout should be rejected");
        assert!(error.to_string().contains("invalid connect_timeout_secs"));
    }

    #[test]
    fn host_can_derive_safe_connection_name() {
        assert_eq!(
            derive_connection_name("192.0.2.10").expect("derived name"),
            "192-0-2-10"
        );
    }

    #[test]
    fn merge_preserves_existing_credential_when_missing_in_import() {
        let existing = SavedConnection {
            credential_id: Some("cred-existing".to_string()),
            host: Some("192.0.2.1".to_string()),
            port: Some(22),
            connect_timeout_secs: Some(30),
            device_model: Some("C9300-48P".to_string()),
            software_version: Some("17.9.5".to_string()),
            serial_number: Some("MANUAL123".to_string()),
            ssh_security: Some(SshSecurityProfile::Balanced),
            linux_shell_flavor: None,
            output_encoding: Default::default(),
            device_profile: Some("cisco".to_string()),
            enabled: true,
            labels: vec!["edge".to_string()],
            vars: serde_json::json!({"site":"lab-a"}),
            groups: vec!["core".to_string()],
        };
        let merged = merge_with_existing(
            Some(&existing),
            SavedConnection {
                credential_id: None,
                host: None,
                port: None,
                connect_timeout_secs: None,
                device_model: None,
                software_version: None,
                serial_number: None,
                ssh_security: None,
                linux_shell_flavor: None,
                output_encoding: Default::default(),
                device_profile: None,
                enabled: true,
                labels: vec![],
                vars: serde_json::json!({}),
                groups: vec![],
            },
            None,
        );
        assert_eq!(merged.credential_id.as_deref(), Some("cred-existing"));
        assert_eq!(merged.host.as_deref(), Some("192.0.2.1"));
        assert_eq!(merged.device_model.as_deref(), Some("C9300-48P"));
        assert_eq!(merged.serial_number.as_deref(), Some("MANUAL123"));
        assert_eq!(merged.software_version.as_deref(), Some("17.9.5"));
    }

    #[test]
    fn parse_row_can_derive_name_from_host() {
        let mut mapping = HashMap::new();
        mapping.insert(0, ColumnKey::Host);
        let row = parse_row(2, &mapping, &["10.0.0.1".to_string()])
            .expect("row parses")
            .expect("row exists");
        assert_eq!(row.name, "10-0-0-1");
    }
}
