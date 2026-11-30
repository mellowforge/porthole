use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use porthole_lib::appdb::AppDb;
use porthole_lib::driver::{self, Driver};
use porthole_lib::error::AppError;
use porthole_lib::export::{ExportFormat, run::run_table_export};
use porthole_lib::model::*;
use porthole_lib::query::RawOutcome;

fn profile(host: &str, postgres: bool, dir: &Path, ssh_port: u16) -> ConnectionProfile {
    let ca = dir.join("ca.crt");
    ConnectionProfile {
        id: String::new(),
        name: host.into(),
        kind: if postgres {
            DbKind::Postgres
        } else {
            DbKind::Mysql
        },
        environment: Environment::Local,
        default_schema: None,
        connect_timeout_secs: 10,
        read_only: false,
        startup_sql: None,
        statement_timeout_secs: None,
        transport: Transport::Network(NetworkTarget {
            host: host.into(),
            port: if postgres { 5432 } else { 3306 },
            user: if postgres { "postgres" } else { "root" }.into(),
            database: "app_test".into(),
            ssl_mode: if host == "maria-ssh-fixture" {
                SslMode::Prefer
            } else {
                SslMode::VerifyFull
            },
            ssl_root_cert: (host != "maria-ssh-fixture").then(|| ca.to_str().unwrap().into()),
            auth_source: None,
            ssh: Some(SshConfig {
                host: "127.0.0.1".into(),
                port: ssh_port,
                user: "porthole".into(),
                auth: SshAuth::KeyFile {
                    private_key_path: dir.join("encrypted-key").to_str().unwrap().into(),
                },
            }),
        }),
    }
}

async fn open(
    db: &AppDb,
    profile: &ConnectionProfile,
    attempt: &SshAttempt,
    passphrase: Option<&str>,
) -> porthole_lib::error::AppResult<std::sync::Arc<dyn Driver>> {
    driver::connect_via_ssh(
        db,
        profile,
        Some("test".into()),
        attempt,
        passphrase.map(str::to_owned),
    )
    .await
}

async fn exercise(driver: &dyn Driver, schema: &str, output: &Path) {
    let query = driver.open_query_session(None).await.unwrap();
    let run = query
        .run("CREATE TABLE ssh_rows (id INTEGER PRIMARY KEY)", &[], 10)
        .await;
    assert!(
        !matches!(run.outcome, RawOutcome::Error { .. }),
        "{:?}",
        run.outcome
    );
    let run = query.run("INSERT INTO ssh_rows VALUES (7)", &[], 10).await;
    assert!(
        !matches!(run.outcome, RawOutcome::Error { .. }),
        "{:?}",
        run.outcome
    );
    assert!(
        driver
            .schema_tree(schema)
            .await
            .unwrap()
            .tables
            .contains(&"ssh_rows".to_string())
    );

    let observer = driver.open_query_session(None).await.unwrap();
    let postgres = driver.kind() == DbKind::Postgres;
    let slow_sql = if postgres {
        "SELECT pg_sleep(20)"
    } else {
        "UPDATE ssh_rows SET id = id WHERE SLEEP(20) = 0"
    };
    let active_query = if postgres {
        "SELECT count(*) FROM pg_stat_activity WHERE pid <> pg_backend_pid() AND state = 'active' AND query LIKE '%pg_sleep(20)%'"
    } else {
        "SELECT count(*) FROM information_schema.PROCESSLIST WHERE ID <> CONNECTION_ID() AND INFO LIKE '%SLEEP(20) = 0%'"
    };
    let running = {
        let query = query.clone();
        tokio::spawn(async move { query.run(slow_sql, &[], 10).await })
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match observer.run(active_query, &[], 10).await.outcome {
                RawOutcome::Rows { rows, .. } if rows[0][0].as_deref() == Some("1") => break,
                RawOutcome::Rows { .. } => tokio::time::sleep(Duration::from_millis(20)).await,
                outcome => panic!("couldn't observe running query: {outcome:?}"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{slow_sql} never appeared in the server's activity list"));
    query.cancel().await.unwrap();
    let result = tokio::time::timeout(Duration::from_secs(5), running)
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(result.outcome, RawOutcome::Error { .. }),
        "{:?}",
        result.outcome
    );

    let table = TableQuery {
        table: TableRef {
            schema: schema.into(),
            name: "ssh_rows".into(),
        },
        filter: None,
        sort: None,
    };
    run_table_export(
        driver,
        &table,
        ExportFormat::Csv,
        output,
        &AtomicBool::new(false),
        &|_| {},
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read_to_string(output).unwrap(), "id\r\n7\r\n");
    observer.close().await;
    query.close().await;
}

#[tokio::test]
#[ignore = "requires the isolated Docker bastion and databases from scripts/test-ssh.sh"]
async fn forwards_database_operations_and_preserves_tls() {
    let dir = std::env::var("PORTHOLE_SSH_FIXTURE_DIR").unwrap();
    let ssh_port = std::env::var("PORTHOLE_SSH_FIXTURE_PORT")
        .unwrap()
        .parse()
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let db = AppDb::open(&temp.path().join("app.db")).await.unwrap();
    let pg = profile("pg-ssh-fixture", true, Path::new(&dir), ssh_port);

    assert!(matches!(
        driver::connect(&pg, None).await,
        Err(AppError::SshConnection(_))
    ));
    let fingerprint = match open(&db, &pg, &SshAttempt::default(), None)
        .await
        .err()
        .unwrap()
    {
        AppError::SshHostKey {
            fingerprint,
            previous_fingerprint: None,
            ..
        } => fingerprint,
        error => panic!("expected first-contact verification: {error:?}"),
    };
    let rejected = SshAttempt {
        approved_fingerprint: Some("SHA256:wrong".into()),
        ..Default::default()
    };
    assert!(matches!(
        open(&db, &pg, &rejected, None).await,
        Err(AppError::SshHostKey { .. })
    ));
    let trusted = SshAttempt {
        approved_fingerprint: Some(fingerprint),
        ..Default::default()
    };
    assert!(matches!(
        open(&db, &pg, &trusted, None).await,
        Err(AppError::SshPassphrase(_))
    ));
    let direct = SshAttempt::default();
    assert!(matches!(
        open(&db, &pg, &direct, Some("incorrect")).await,
        Err(AppError::SshPassphrase(_))
    ));

    for (host, postgres) in [
        ("pg-ssh-fixture", true),
        ("mysql-ssh-fixture", false),
        ("maria-ssh-fixture", false),
    ] {
        let mut profile = profile(host, postgres, Path::new(&dir), ssh_port);
        let driver = open(&db, &profile, &direct, Some("fixture-passphrase"))
            .await
            .unwrap();
        let Transport::Network(target) = &mut profile.transport else {
            unreachable!()
        };
        target.ssh.as_mut().unwrap().auth = SshAuth::Agent { provider: None };
        let other_window = open(&db, &profile, &direct, None).await.unwrap();
        assert!(!other_window.server_version().await.unwrap().is_empty());
        let schema = if postgres { "public" } else { "app_test" };
        exercise(
            driver.as_ref(),
            schema,
            &temp.path().join(format!("{host}.csv")),
        )
        .await;
        driver.close().await;
        assert!(
            other_window
                .schema_tree(schema)
                .await
                .unwrap()
                .tables
                .contains(&"ssh_rows".to_string())
        );
        other_window.close().await;

        if host != "maria-ssh-fixture" {
            let Transport::Network(target) = &mut profile.transport else {
                unreachable!()
            };
            target.host = if postgres {
                "pg-ssh-wrong-name"
            } else {
                "mysql-ssh-wrong-name"
            }
            .into();
            assert!(matches!(
                open(&db, &profile, &direct, None).await,
                Err(AppError::Connection(_))
            ));
        }
    }
}
