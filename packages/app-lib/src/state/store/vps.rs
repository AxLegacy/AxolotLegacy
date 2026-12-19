// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

//! SQLite persistence and non-sensitive recovery snapshots for VPS nodes,
//! TOFU host keys, and cached runtimes.

use chrono::Utc;
use sqlx::Row;

use super::Handle;

use crate::Result;
use crate::api::vps::types::{
    VpsAuthKind, VpsInstance, VpsJavaRuntime, VpsKeepaliveBackend,
    VpsNodeRecord,
};

const VPS_SCHEMA_STATEMENTS: &[&str] = &[
    r#"
    CREATE TABLE IF NOT EXISTS main.vps_nodes (
        id                  TEXT PRIMARY KEY NOT NULL,
        name                TEXT NOT NULL,
        host                TEXT NOT NULL,
        port                INTEGER NOT NULL DEFAULT 22,
        username            TEXT NOT NULL,
        auth_kind           TEXT NOT NULL,
        credential_ref      TEXT,
        has_passphrase      INTEGER NOT NULL DEFAULT 0,
        public_key_openssh  TEXT,
        arch                TEXT,
        libc                TEXT,
        os_pretty_name      TEXT,
        keepalive_backend   TEXT,
        created_at          INTEGER NOT NULL,
        updated_at          INTEGER NOT NULL
    )
    "#,
    r#"
    CREATE TABLE IF NOT EXISTS main.vps_host_keys (
        host                TEXT NOT NULL,
        port                INTEGER NOT NULL,
        key_algorithm       TEXT NOT NULL,
        fingerprint_sha256  TEXT NOT NULL,
        first_trusted_at    INTEGER NOT NULL,
        last_verified_at    INTEGER NOT NULL,
        PRIMARY KEY (host, port, key_algorithm)
    )
    "#,
    r#"
    CREATE TABLE IF NOT EXISTS main.vps_node_runtimes (
        id                  TEXT PRIMARY KEY NOT NULL,
        node_id             TEXT NOT NULL REFERENCES vps_nodes(id) ON DELETE CASCADE,
        java_path           TEXT NOT NULL,
        version             TEXT NOT NULL,
        major_version       INTEGER NOT NULL,
        vendor              TEXT,
        arch                TEXT,
        managed_by_axolotl  INTEGER NOT NULL DEFAULT 0,
        last_checked_at     INTEGER NOT NULL,
        UNIQUE (node_id, java_path)
    )
    "#,
    r#"
    CREATE TABLE IF NOT EXISTS main.vps_instances (
        id                  TEXT PRIMARY KEY NOT NULL,
        node_id             TEXT NOT NULL REFERENCES vps_nodes(id) ON DELETE CASCADE,
        name                TEXT NOT NULL,
        jar_name            TEXT NOT NULL DEFAULT 'server.jar',
        work_dir            TEXT NOT NULL,
        server_type         TEXT NOT NULL,
        game_version        TEXT NOT NULL,
        loader_version      TEXT,
        java_path           TEXT NOT NULL,
        memory_mb           INTEGER NOT NULL,
        jvm_args_json       TEXT NOT NULL DEFAULT '[]',
        port                INTEGER NOT NULL DEFAULT 25565,
        eula_accepted       INTEGER NOT NULL DEFAULT 0,
        created_at          INTEGER NOT NULL,
        updated_at          INTEGER NOT NULL
    )
    "#,
    "CREATE TABLE IF NOT EXISTS main.vps_pending_credential_cleanup (credential_ref TEXT PRIMARY KEY NOT NULL)",
    "CREATE INDEX IF NOT EXISTS main.idx_vps_instances_node_id ON vps_instances(node_id)",
    "CREATE INDEX IF NOT EXISTS main.idx_vps_node_runtimes_node_id ON vps_node_runtimes(node_id)",
];

/// Installs the durable VPS schema on `main` once during database startup.
pub(crate) async fn install_schema(
    connection: &mut sqlx::SqliteConnection,
) -> std::result::Result<(), sqlx::Error> {
    for &stmt in VPS_SCHEMA_STATEMENTS {
        sqlx::query(stmt).execute(&mut *connection).await?;
    }

    // Upgrade older development databases that predate additive columns.
    let node_columns = sqlx::query("PRAGMA main.table_info(vps_nodes)")
        .fetch_all(&mut *connection)
        .await?;
    let has_public_key = node_columns.iter().any(|row| {
        row.try_get::<String, _>("name")
            .is_ok_and(|name| name == "public_key_openssh")
    });
    if !has_public_key {
        sqlx::query(
            "ALTER TABLE main.vps_nodes ADD COLUMN public_key_openssh TEXT",
        )
        .execute(&mut *connection)
        .await?;
    }

    let instance_columns = sqlx::query("PRAGMA main.table_info(vps_instances)")
        .fetch_all(&mut *connection)
        .await?;
    let has_jar_name = instance_columns.iter().any(|row| {
        row.try_get::<String, _>("name")
            .is_ok_and(|name| name == "jar_name")
    });
    if !has_jar_name {
        sqlx::query(
            "ALTER TABLE main.vps_instances ADD COLUMN jar_name TEXT NOT NULL DEFAULT 'server.jar'",
        )
        .execute(&mut *connection)
        .await?;
    }

    // Normalize trailing slashes on existing work_dir records, deduplicate any
    // historical (node_id, work_dir) duplicates keeping the newest entry, then
    // enforce uniqueness at the SQLite level (#25).
    sqlx::query(
        "UPDATE main.vps_instances
         SET work_dir = RTRIM(work_dir, '/')
         WHERE work_dir LIKE '%/' AND work_dir <> '/'",
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query(
        r#"
        DELETE FROM main.vps_instances
        WHERE id NOT IN (
            SELECT id FROM (
                SELECT id,
                       ROW_NUMBER() OVER (
                           PARTITION BY node_id, work_dir
                           ORDER BY updated_at DESC, created_at DESC, id ASC
                       ) AS rn
                FROM main.vps_instances
            )
            WHERE rn = 1
        )
        "#,
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query(
        "CREATE UNIQUE INDEX IF NOT EXISTS main.idx_vps_instances_node_work_dir
         ON vps_instances(node_id, work_dir)",
    )
    .execute(&mut *connection)
    .await?;

    Ok(())
}

pub(crate) async fn list_nodes(data: &Handle) -> Result<Vec<VpsNodeRecord>> {
    let rows = sqlx::query(
        r#"
        SELECT id, name, host, port, username, auth_kind, credential_ref,
               has_passphrase, public_key_openssh, arch, libc, os_pretty_name,
               keepalive_backend, created_at, updated_at
        FROM vps_nodes
        ORDER BY LOWER(name) ASC, created_at ASC
        "#,
    )
    .fetch_all(data.pool())
    .await?;

    let mut nodes = Vec::with_capacity(rows.len());
    for row in rows {
        nodes.push(row_to_node_record(&row));
    }
    Ok(nodes)
}

pub(crate) async fn get_node(
    data: &Handle,
    node_id: &str,
) -> Result<Option<VpsNodeRecord>> {
    let row = sqlx::query(
        r#"
        SELECT id, name, host, port, username, auth_kind, credential_ref,
               has_passphrase, public_key_openssh, arch, libc, os_pretty_name,
               keepalive_backend, created_at, updated_at
        FROM vps_nodes
        WHERE id = ?1
        "#,
    )
    .bind(node_id)
    .fetch_optional(data.pool())
    .await?;

    Ok(row.as_ref().map(row_to_node_record))
}

pub(crate) async fn insert_node(
    data: &Handle,
    record: &VpsNodeRecord,
) -> Result<()> {
    sqlx::query(
        r#"
        INSERT INTO vps_nodes (
            id, name, host, port, username, auth_kind, credential_ref,
            has_passphrase, public_key_openssh, arch, libc, os_pretty_name,
            keepalive_backend, created_at, updated_at
        )
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
        "#,
    )
    .bind(&record.id)
    .bind(&record.name)
    .bind(&record.host)
    .bind(i64::from(record.port))
    .bind(&record.username)
    .bind(record.auth_kind.as_str())
    .bind(&record.credential_ref)
    .bind(i64::from(record.has_passphrase))
    .bind(&record.public_key_openssh)
    .bind(&record.arch)
    .bind(&record.libc)
    .bind(&record.os_pretty_name)
    .bind(record.keepalive_backend.as_str())
    .bind(record.created_at)
    .bind(record.updated_at)
    .execute(data.pool())
    .await?;

    Ok(())
}

/// Updates an existing node without ever resurrecting a concurrently deleted
/// row. Returns `true` if the row existed and was updated.
pub(crate) async fn update_node_existing(
    data: &Handle,
    record: &VpsNodeRecord,
) -> Result<bool> {
    let res = sqlx::query(
        r#"
        UPDATE vps_nodes
        SET name = ?2,
            host = ?3,
            port = ?4,
            username = ?5,
            auth_kind = ?6,
            credential_ref = ?7,
            has_passphrase = ?8,
            public_key_openssh = ?9,
            arch = ?10,
            libc = ?11,
            os_pretty_name = ?12,
            keepalive_backend = ?13,
            updated_at = ?14
        WHERE id = ?1
        "#,
    )
    .bind(&record.id)
    .bind(&record.name)
    .bind(&record.host)
    .bind(i64::from(record.port))
    .bind(&record.username)
    .bind(record.auth_kind.as_str())
    .bind(&record.credential_ref)
    .bind(i64::from(record.has_passphrase))
    .bind(&record.public_key_openssh)
    .bind(&record.arch)
    .bind(&record.libc)
    .bind(&record.os_pretty_name)
    .bind(record.keepalive_backend.as_str())
    .bind(record.updated_at)
    .execute(data.pool())
    .await?;

    Ok(res.rows_affected() > 0)
}

/// Updates probed host metadata for an existing node without ever resurrecting
/// a node that was deleted concurrently (#11). Returns `true` if the row existed.
pub(crate) async fn update_node_probe_info(
    data: &Handle,
    node_id: &str,
    arch: Option<&str>,
    libc: Option<&str>,
    os_pretty_name: Option<&str>,
    keepalive_backend: VpsKeepaliveBackend,
    updated_at: i64,
) -> Result<bool> {
    let res = sqlx::query(
        r#"
        UPDATE vps_nodes
        SET arch = ?2,
            libc = ?3,
            os_pretty_name = ?4,
            keepalive_backend = ?5,
            updated_at = ?6
        WHERE id = ?1
        "#,
    )
    .bind(node_id)
    .bind(arch)
    .bind(libc)
    .bind(os_pretty_name)
    .bind(keepalive_backend.as_str())
    .bind(updated_at)
    .execute(data.pool())
    .await?;
    Ok(res.rows_affected() > 0)
}

pub(crate) async fn delete_node(data: &Handle, node_id: &str) -> Result<()> {
    let mut transaction = data.pool().begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query(
        "INSERT OR IGNORE INTO vps_pending_credential_cleanup (credential_ref)
         SELECT credential_ref FROM vps_nodes WHERE id = ?1 AND credential_ref IS NOT NULL",
    )
    .bind(node_id)
    .execute(&mut *transaction)
    .await?;
    sqlx::query("DELETE FROM vps_nodes WHERE id = ?1")
        .bind(node_id)
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;
    Ok(())
}

pub(crate) async fn track_pending_credential(
    data: &Handle,
    reference: &str,
) -> Result<()> {
    sqlx::query("INSERT OR IGNORE INTO vps_pending_credential_cleanup (credential_ref) VALUES (?1)")
        .bind(reference)
        .execute(data.pool())
        .await?;
    Ok(())
}

pub(crate) async fn forget_pending_credential(
    data: &Handle,
    reference: &str,
) -> Result<()> {
    sqlx::query(
        "DELETE FROM vps_pending_credential_cleanup WHERE credential_ref = ?1",
    )
    .bind(reference)
    .execute(data.pool())
    .await?;
    Ok(())
}

pub(crate) async fn pending_credentials(data: &Handle) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT credential_ref FROM vps_pending_credential_cleanup",
    )
    .fetch_all(data.pool())
    .await?)
}

pub(crate) async fn credential_is_referenced(
    data: &Handle,
    reference: &str,
) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM vps_nodes WHERE credential_ref = ?1)",
    )
    .bind(reference)
    .fetch_one(data.pool())
    .await?)
}

pub(crate) async fn count_instances_for_node(
    data: &Handle,
    node_id: &str,
) -> Result<u32> {
    let row = sqlx::query(
        "SELECT COUNT(*) AS cnt FROM vps_instances WHERE node_id = ?1",
    )
    .bind(node_id)
    .fetch_one(data.pool())
    .await?;
    let count: i64 = row.try_get("cnt").unwrap_or(0);
    Ok(u32::try_from(count.max(0)).unwrap_or(0))
}

/// Looks up a pinned key, preferring the presented algorithm when several were recorded.
pub(crate) async fn get_trusted_host_key_for_probe(
    data: &Handle,
    host: &str,
    port: u16,
    key_algorithm: &str,
) -> Result<Option<(String, String)>> {
    let key = sqlx::query_as(
        r#"
        SELECT key_algorithm, fingerprint_sha256
        FROM vps_host_keys
        WHERE host = ?1 AND port = ?2
        ORDER BY (key_algorithm = ?3) DESC, last_verified_at DESC, key_algorithm
        LIMIT 1
        "#,
    )
    .bind(host)
    .bind(i64::from(port))
    .bind(key_algorithm)
    .fetch_optional(data.pool())
    .await?;
    Ok(key)
}

/// Records the first key for an endpoint or replaces a key after explicit confirmation.
pub(crate) async fn upsert_trusted_host_key(
    data: &Handle,
    host: &str,
    port: u16,
    key_algorithm: &str,
    fingerprint_sha256: &str,
    allow_replace_mismatch: bool,
) -> Result<bool> {
    let now = Utc::now().timestamp();
    let mut transaction = data.pool().begin_with("BEGIN IMMEDIATE").await?;
    let write = sqlx::query(
        r#"
        INSERT INTO vps_host_keys (
            host, port, key_algorithm, fingerprint_sha256,
            first_trusted_at, last_verified_at
        )
        SELECT ?1, ?2, ?3, ?4, ?5, ?5
        WHERE ?6
           OR NOT EXISTS (
               SELECT 1 FROM vps_host_keys WHERE host = ?1 AND port = ?2
           )
           OR EXISTS (
               SELECT 1 FROM vps_host_keys
               WHERE host = ?1 AND port = ?2 AND key_algorithm = ?3
                 AND fingerprint_sha256 = ?4
           )
        ON CONFLICT(host, port, key_algorithm) DO UPDATE SET
            fingerprint_sha256 = excluded.fingerprint_sha256,
            last_verified_at = excluded.last_verified_at
        "#,
    )
    .bind(host)
    .bind(i64::from(port))
    .bind(key_algorithm)
    .bind(fingerprint_sha256)
    .bind(now)
    .bind(allow_replace_mismatch)
    .execute(&mut *transaction)
    .await?;

    if allow_replace_mismatch {
        sqlx::query(
            "DELETE FROM vps_host_keys WHERE host = ?1 AND port = ?2 AND key_algorithm <> ?3",
        )
        .bind(host)
        .bind(i64::from(port))
        .bind(key_algorithm)
        .execute(&mut *transaction)
        .await?;
    }

    transaction.commit().await?;
    Ok(write.rows_affected() != 0)
}

pub(crate) async fn touch_host_key_verified(
    data: &Handle,
    host: &str,
    port: u16,
    key_algorithm: &str,
) -> Result<()> {
    let now = Utc::now().timestamp();
    sqlx::query(
        r#"
        UPDATE vps_host_keys
        SET last_verified_at = ?4
        WHERE host = ?1 AND port = ?2 AND key_algorithm = ?3
        "#,
    )
    .bind(host)
    .bind(i64::from(port))
    .bind(key_algorithm)
    .bind(now)
    .execute(data.pool())
    .await?;
    Ok(())
}

// --- Phase 2: Java Runtimes & Server Instances persistence ---

pub(crate) async fn list_node_runtimes(
    data: &Handle,
    node_id: &str,
) -> Result<Vec<VpsJavaRuntime>> {
    let rows = sqlx::query(
        r#"
        SELECT id, node_id, java_path, version, major_version, vendor, arch,
               managed_by_axolotl, last_checked_at
        FROM vps_node_runtimes
        WHERE node_id = ?1
        ORDER BY major_version DESC, managed_by_axolotl DESC, java_path ASC
        "#,
    )
    .bind(node_id)
    .fetch_all(data.pool())
    .await?;

    Ok(rows
        .iter()
        .map(|row| VpsJavaRuntime {
            id: row.try_get("id").unwrap_or_default(),
            node_id: row.try_get("node_id").unwrap_or_default(),
            java_path: row.try_get("java_path").unwrap_or_default(),
            version: row.try_get("version").unwrap_or_default(),
            major_version: u32::try_from(
                row.try_get::<i64, _>("major_version").unwrap_or(0).max(0),
            )
            .unwrap_or(0),
            vendor: row.try_get("vendor").ok().flatten(),
            arch: row.try_get("arch").ok().flatten(),
            managed_by_axolotl: row
                .try_get::<i64, _>("managed_by_axolotl")
                .unwrap_or(0)
                != 0,
            last_checked_at: row.try_get("last_checked_at").unwrap_or(0),
        })
        .collect())
}

pub(crate) async fn replace_node_runtimes(
    data: &Handle,
    node_id: &str,
    runtimes: &[VpsJavaRuntime],
) -> Result<()> {
    if runtimes.iter().any(|runtime| runtime.node_id != node_id) {
        return Err(crate::ErrorKind::InputError(
            "Java runtime belongs to a different VPS node".to_string(),
        )
        .as_error());
    }

    let mut transaction = data.pool().begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("DELETE FROM vps_node_runtimes WHERE node_id = ?1")
        .bind(node_id)
        .execute(&mut *transaction)
        .await?;

    for rt in runtimes {
        sqlx::query(
            r#"
            INSERT INTO vps_node_runtimes (
                id, node_id, java_path, version, major_version, vendor, arch,
                managed_by_axolotl, last_checked_at
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
            "#,
        )
        .bind(&rt.id)
        .bind(&rt.node_id)
        .bind(&rt.java_path)
        .bind(&rt.version)
        .bind(i64::from(rt.major_version))
        .bind(&rt.vendor)
        .bind(&rt.arch)
        .bind(i64::from(rt.managed_by_axolotl))
        .bind(rt.last_checked_at)
        .execute(&mut *transaction)
        .await?;
    }
    transaction.commit().await?;
    Ok(())
}

pub(crate) async fn list_instances_for_node(
    data: &Handle,
    node_id: &str,
) -> Result<Vec<VpsInstance>> {
    let rows = sqlx::query(
        r#"
        SELECT id, node_id, name, jar_name, work_dir, server_type, game_version,
               loader_version, java_path, memory_mb, jvm_args_json, port,
               eula_accepted, created_at, updated_at
        FROM vps_instances
        WHERE node_id = ?1
        ORDER BY LOWER(name) ASC, created_at ASC
        "#,
    )
    .bind(node_id)
    .fetch_all(data.pool())
    .await?;

    Ok(rows.iter().map(row_to_instance).collect())
}

pub(crate) async fn get_instance(
    data: &Handle,
    instance_id: &str,
) -> Result<Option<VpsInstance>> {
    let row = sqlx::query(
        r#"
        SELECT id, node_id, name, jar_name, work_dir, server_type, game_version,
               loader_version, java_path, memory_mb, jvm_args_json, port,
               eula_accepted, created_at, updated_at
        FROM vps_instances
        WHERE id = ?1
        "#,
    )
    .bind(instance_id)
    .fetch_optional(data.pool())
    .await?;

    Ok(row.as_ref().map(row_to_instance))
}

fn normalize_store_work_dir(work_dir: &str) -> String {
    if work_dir == "/" {
        "/".to_string()
    } else {
        work_dir.trim_end_matches('/').to_string()
    }
}

pub(crate) async fn insert_instance(
    data: &Handle,
    instance: &VpsInstance,
) -> Result<()> {
    let jvm_args_json = serde_json::to_string(&instance.jvm_args)?;
    let normalized_work_dir = normalize_store_work_dir(&instance.work_dir);
    let res = sqlx::query(
        r#"
        INSERT INTO vps_instances (
            id, node_id, name, jar_name, work_dir, server_type, game_version,
            loader_version, java_path, memory_mb, jvm_args_json, port,
            eula_accepted, created_at, updated_at
        )
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
        "#,
    )
    .bind(&instance.id)
    .bind(&instance.node_id)
    .bind(&instance.name)
    .bind(&instance.jar_name)
    .bind(&normalized_work_dir)
    .bind(&instance.server_type)
    .bind(&instance.game_version)
    .bind(&instance.loader_version)
    .bind(&instance.java_path)
    .bind(i64::from(instance.memory_mb))
    .bind(&jvm_args_json)
    .bind(i64::from(instance.port))
    .bind(i64::from(instance.eula_accepted))
    .bind(instance.created_at)
    .bind(instance.updated_at)
    .execute(data.pool())
    .await;

    match res {
        Ok(_) => Ok(()),
        Err(sqlx::Error::Database(db_err))
            if db_err.is_unique_violation()
                || db_err.message().contains("UNIQUE constraint failed") =>
        {
            Err(crate::ErrorKind::InputError(format!(
                "An instance for directory '{normalized_work_dir}' is already managed on this node"
            ))
            .as_error())
        }
        Err(err) => Err(err.into()),
    }
}

/// Updates an existing instance row without resurrecting a concurrently deleted
/// instance (#11). Returns `true` if the row existed.
pub(crate) async fn update_instance_existing(
    data: &Handle,
    instance: &VpsInstance,
) -> Result<bool> {
    let jvm_args_json = serde_json::to_string(&instance.jvm_args)?;
    let res = sqlx::query(
        r#"
        UPDATE vps_instances
        SET name = ?2,
            jar_name = ?3,
            java_path = ?4,
            memory_mb = ?5,
            jvm_args_json = ?6,
            port = ?7,
            eula_accepted = ?8,
            updated_at = ?9
        WHERE id = ?1
        "#,
    )
    .bind(&instance.id)
    .bind(&instance.name)
    .bind(&instance.jar_name)
    .bind(&instance.java_path)
    .bind(i64::from(instance.memory_mb))
    .bind(&jvm_args_json)
    .bind(i64::from(instance.port))
    .bind(i64::from(instance.eula_accepted))
    .bind(instance.updated_at)
    .execute(data.pool())
    .await?;
    Ok(res.rows_affected() > 0)
}

/// Updates only `port` and `updated_at` on an existing instance without
/// resurrecting a deleted row (#11).
pub(crate) async fn update_instance_port(
    data: &Handle,
    instance_id: &str,
    port: u16,
    updated_at: i64,
) -> Result<bool> {
    let res = sqlx::query(
        "UPDATE vps_instances SET port = ?2, updated_at = ?3 WHERE id = ?1",
    )
    .bind(instance_id)
    .bind(i64::from(port))
    .bind(updated_at)
    .execute(data.pool())
    .await?;
    Ok(res.rows_affected() > 0)
}

pub(crate) async fn delete_instance(
    data: &Handle,
    instance_id: &str,
) -> Result<()> {
    sqlx::query("DELETE FROM vps_instances WHERE id = ?1")
        .bind(instance_id)
        .execute(data.pool())
        .await?;
    Ok(())
}

fn row_to_instance(row: &sqlx::sqlite::SqliteRow) -> VpsInstance {
    let jvm_raw: String = row
        .try_get("jvm_args_json")
        .unwrap_or_else(|_| "[]".to_string());
    let jvm_args: Vec<String> =
        serde_json::from_str(&jvm_raw).unwrap_or_default();
    let mem: i64 = row.try_get("memory_mb").unwrap_or(2048);
    let port: i64 = row.try_get("port").unwrap_or(25565);
    VpsInstance {
        id: row.try_get("id").unwrap_or_default(),
        node_id: row.try_get("node_id").unwrap_or_default(),
        name: row.try_get("name").unwrap_or_default(),
        jar_name: row
            .try_get("jar_name")
            .unwrap_or_else(|_| "server.jar".to_string()),
        work_dir: row.try_get("work_dir").unwrap_or_default(),
        server_type: row.try_get("server_type").unwrap_or_default(),
        game_version: row.try_get("game_version").unwrap_or_default(),
        loader_version: row.try_get("loader_version").ok().flatten(),
        java_path: row.try_get("java_path").unwrap_or_default(),
        memory_mb: u32::try_from(mem.max(256)).unwrap_or(2048),
        jvm_args,
        port: u16::try_from(port.clamp(1, 65535)).unwrap_or(25565),
        eula_accepted: row.try_get::<i64, _>("eula_accepted").unwrap_or(0) != 0,
        created_at: row.try_get("created_at").unwrap_or(0),
        updated_at: row.try_get("updated_at").unwrap_or(0),
    }
}

fn row_to_node_record(row: &sqlx::sqlite::SqliteRow) -> VpsNodeRecord {
    let port_i64: i64 = row.try_get("port").unwrap_or(22);
    let auth_raw: String = row.try_get("auth_kind").unwrap_or_default();
    let keepalive_raw: Option<String> = row.try_get("keepalive_backend").ok();
    let has_pass: i64 = row.try_get("has_passphrase").unwrap_or(0);

    VpsNodeRecord {
        id: row.try_get("id").unwrap_or_default(),
        name: row.try_get("name").unwrap_or_default(),
        host: row.try_get("host").unwrap_or_default(),
        port: u16::try_from(port_i64.clamp(1, 65535)).unwrap_or(22),
        username: row.try_get("username").unwrap_or_default(),
        auth_kind: VpsAuthKind::parse(&auth_raw)
            .unwrap_or(VpsAuthKind::Password),
        credential_ref: row.try_get("credential_ref").ok().flatten(),
        has_passphrase: has_pass != 0,
        public_key_openssh: row.try_get("public_key_openssh").ok().flatten(),
        arch: row.try_get("arch").ok().flatten(),
        libc: row.try_get("libc").ok().flatten(),
        os_pretty_name: row.try_get("os_pretty_name").ok().flatten(),
        keepalive_backend: keepalive_raw
            .as_deref()
            .map(VpsKeepaliveBackend::parse)
            .unwrap_or(VpsKeepaliveBackend::None),
        created_at: row.try_get("created_at").unwrap_or(0),
        updated_at: row.try_get("updated_at").unwrap_or(0),
    }
}

#[cfg(test)]
mod tests {
    use sqlx::{Connection, SqliteConnection};

    use super::install_schema;

    #[tokio::test]
    async fn tracks_deleted_node_credentials_without_losing_the_reference() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        {
            let mut connection = pool.acquire().await.unwrap();
            install_schema(&mut connection).await.unwrap();
            sqlx::query(
                "INSERT INTO vps_nodes (id, name, host, username, auth_kind, credential_ref, created_at, updated_at)
                 VALUES ('node', 'VPS', 'example.invalid', 'minecraft', 'password', 'credential', 1, 1)",
            )
            .execute(&mut *connection)
            .await
            .unwrap();
        }
        let data = super::Handle::new(pool);
        assert!(
            super::credential_is_referenced(&data, "credential")
                .await
                .unwrap()
        );
        super::delete_node(&data, "node").await.unwrap();
        assert!(
            !super::credential_is_referenced(&data, "credential")
                .await
                .unwrap()
        );
        assert_eq!(
            super::pending_credentials(&data).await.unwrap(),
            ["credential"]
        );
        super::forget_pending_credential(&data, "credential")
            .await
            .unwrap();
        assert!(super::pending_credentials(&data).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn installs_and_upgrades_vps_schema() {
        for upgrade in [false, true] {
            let mut connection =
                SqliteConnection::connect("sqlite::memory:").await.unwrap();
            if upgrade {
                install_schema(&mut connection).await.unwrap();
                sqlx::query(
                    "ALTER TABLE main.vps_nodes DROP COLUMN public_key_openssh",
                )
                .execute(&mut connection)
                .await
                .unwrap();
                sqlx::query(
                    "ALTER TABLE main.vps_instances DROP COLUMN jar_name",
                )
                .execute(&mut connection)
                .await
                .unwrap();
                sqlx::query(
                    "INSERT INTO vps_nodes (id, name, host, username, auth_kind, created_at, updated_at)
                     VALUES ('node', 'VPS', 'example.invalid', 'minecraft', 'password', 1, 1)",
                )
                .execute(&mut connection)
                .await
                .unwrap();
                sqlx::query(
                    "INSERT INTO vps_instances (id, node_id, name, work_dir, server_type, game_version,
                     java_path, memory_mb, created_at, updated_at)
                     VALUES ('instance', 'node', 'Server', '/home/minecraft/server', 'vanilla',
                     '1.21.1', '/usr/bin/java', 1024, 1, 1)",
                )
                .execute(&mut connection)
                .await
                .unwrap();
            }

            install_schema(&mut connection).await.unwrap();
            install_schema(&mut connection).await.unwrap();

            let public_key: Option<(Option<String>,)> = sqlx::query_as(
                "SELECT public_key_openssh FROM vps_nodes WHERE id = 'node'",
            )
            .fetch_optional(&mut connection)
            .await
            .unwrap();
            assert_eq!(public_key, upgrade.then_some((None,)));
            let jar_name: Option<String> = sqlx::query_scalar(
                "SELECT jar_name FROM vps_instances WHERE id = 'instance'",
            )
            .fetch_optional(&mut connection)
            .await
            .unwrap();
            assert_eq!(jar_name.as_deref(), upgrade.then_some("server.jar"));
            let foreign_key_errors = sqlx::query("PRAGMA foreign_key_check")
                .fetch_all(&mut connection)
                .await
                .unwrap();
            assert!(foreign_key_errors.is_empty());
        }
    }

    #[tokio::test]
    async fn late_updates_do_not_resurrect_deleted_rows_and_unique_work_dir_enforced()
     {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        {
            let mut connection = pool.acquire().await.unwrap();
            install_schema(&mut connection).await.unwrap();
        }
        let data = super::Handle::new(pool);

        let node = super::VpsNodeRecord {
            id: "node-1".to_string(),
            name: "VPS".to_string(),
            host: "example.invalid".to_string(),
            port: 22,
            username: "mc".to_string(),
            auth_kind: super::VpsAuthKind::Password,
            credential_ref: None,
            has_passphrase: false,
            public_key_openssh: None,
            arch: None,
            libc: None,
            os_pretty_name: None,
            keepalive_backend: super::VpsKeepaliveBackend::Tmux,
            created_at: 1,
            updated_at: 1,
        };
        super::insert_node(&data, &node).await.unwrap();

        let inst1 = super::VpsInstance {
            id: "inst-1".to_string(),
            node_id: "node-1".to_string(),
            name: "Vanilla".to_string(),
            jar_name: "server.jar".to_string(),
            work_dir: "/opt/mc/".to_string(),
            server_type: "vanilla".to_string(),
            game_version: "1.21.11".to_string(),
            loader_version: None,
            java_path: "/usr/bin/java".to_string(),
            memory_mb: 2048,
            jvm_args: vec![],
            port: 25565,
            eula_accepted: true,
            created_at: 1,
            updated_at: 1,
        };
        super::insert_instance(&data, &inst1).await.unwrap();

        // Duplicate work_dir on same node must be rejected (#25).
        let mut inst_dup = inst1.clone();
        inst_dup.id = "inst-2".to_string();
        inst_dup.work_dir = "/opt/mc".to_string();
        assert!(super::insert_instance(&data, &inst_dup).await.is_err());

        // Delete instance and verify late update affects 0 rows (#11).
        super::delete_instance(&data, "inst-1").await.unwrap();
        assert!(
            !super::update_instance_existing(&data, &inst1)
                .await
                .unwrap()
        );
        assert!(
            super::get_instance(&data, "inst-1")
                .await
                .unwrap()
                .is_none()
        );

        // Delete node and verify late probe update affects 0 rows (#11).
        super::delete_node(&data, "node-1").await.unwrap();
        assert!(
            !super::update_node_probe_info(
                &data,
                "node-1",
                Some("x86_64"),
                Some("glibc"),
                Some("Ubuntu"),
                super::VpsKeepaliveBackend::Tmux,
                2,
            )
            .await
            .unwrap()
        );
        assert!(super::get_node(&data, "node-1").await.unwrap().is_none());
    }
}
