//! The functions that do something a read-only transaction lets through: they
//! act on the server, on other sessions, on files or on other machines, run
//! SQL given as a text, tidy an index or move a sequence.

use super::Engine;
use std::collections::HashSet;

/// Whether this one does. `known` asks only for the ones known by their whole
/// name, where it may be a table's or a column's.
pub(super) fn acts(
    engine: Engine,
    schema: Option<&str>,
    name: &str,
    known: bool,
    volatile: &HashSet<String>,
) -> bool {
    let begins = |all: &[&str]| all.iter().any(|with| name.starts_with(with));
    match engine {
        Engine::Postgres => {
            // The server cuts a longer name, and looks for what is left.
            let name = &name[..name.floor_char_boundary(63)];
            if volatile.contains(name) && !postgres_harmless(name) || ALONE.contains(&name) {
                return true;
            }
            !known && (schema.is_some_and(postgres_acts_in) || postgres_acts(name))
        }
        Engine::MySql => {
            begins(&[
                "sys_",
                "group_replication_",
                "asynchronous_connection_failover_",
                "audit_",
                "keyring_",
                "mysql_firewall_",
                "firewall_",
                "version_tokens_",
                "service_",
                "gen_dictionary_",
                "masking_dictionary",
                "mysql_query_attribute_set",
                "http_",
                "telemetry_",
                "test_",
                "wsrep_",
                "spider_",
                // Aurora's.
                "lambda_",
            ]) || [
                "get_lock",
                "release_lock",
                "release_all_locks",
                "load_file",
                "master_pos_wait",
                "master_gtid_wait",
                "source_pos_wait",
                "wait_for_executed_gtid_set",
                "wait_until_sql_thread_after_gtids",
                "set_user_id",
                "nextval",
                "setval",
                "flush_rewrite_rules",
                "load_rewrite_rules",
            ]
            .contains(&name)
        }
        Engine::Sqlite => {
            begins(&[
                "fts3_tokenizer",
                "writefile",
                "edit",
                "readfile",
                "fsdir",
                "shell",
            ]) || name == "load_extension"
        }
        Engine::Mongo => true,
    }
}

/// The schemas of the extensions that leave the server: Aurora's, Azure's,
/// Google's, and the packages that do as Oracle's.
fn postgres_acts_in(schema: &str) -> bool {
    ["aws_", "azure_", "google_ml", "utl_", "dbms_", "dblink"]
        .iter()
        .any(|with| schema.starts_with(with))
        || ["net", "cron", "lambda"].contains(&schema)
}

fn postgres_acts(name: &str) -> bool {
    name.starts_with("pg_") && !postgres_tells(name)
        || [
            "dblink",
            "lo_",
            "http",
            "query_to_xml",
            "cursor_to_xml",
            "crosstab",
            "connectby",
            "ts_stat",
            "ts_rewrite",
            "run_command_on_",
            "postgres_fdw_disconnect",
            "binary_upgrade_",
            "brin_summarize_",
            "brin_desummarize_",
            "gin_clean_pending_",
            "lambda_",
            "query_export_to_",
            "table_import_from_",
        ]
        .iter()
        .any(|with| name.starts_with(with))
        || [
            "loread",
            "lowrite",
            "set_config",
            "setval",
            "nextval",
            "txid_current",
            "nextval_internal",
            "system",
            "exec",
            "blob_get",
            "blob_list",
            "blob_put",
            "oracle_execute",
        ]
        .contains(&name)
}

/// The ones that act with a single argument, for a server that didn't tell
/// its own: they can be called as a column of it.
const ALONE: [&str; 50] = [
    "brin_summarize_new_values",
    "gin_clean_pending_list",
    "dblink",
    "dblink_cancel_query",
    "dblink_close",
    "dblink_connect",
    "dblink_connect_u",
    "dblink_disconnect",
    "dblink_exec",
    "dblink_get_notify",
    "dblink_get_result",
    "http",
    "http_delete",
    "http_get",
    "http_head",
    "http_post",
    "lo_close",
    "lo_creat",
    "lo_create",
    "lo_import",
    "lo_unlink",
    "nextval",
    "pg_advisory_lock",
    "pg_advisory_lock_shared",
    "pg_advisory_unlock",
    "pg_advisory_unlock_shared",
    "pg_advisory_xact_lock",
    "pg_advisory_xact_lock_shared",
    "pg_backup_start",
    "pg_backup_stop",
    "pg_cancel_backend",
    "pg_create_physical_replication_slot",
    "pg_create_restore_point",
    "pg_drop_replication_slot",
    "pg_import_system_collations",
    "pg_log_backend_memory_contexts",
    "pg_ls_dir",
    "pg_prewarm",
    "pg_promote",
    "pg_read_binary_file",
    "pg_read_file",
    "pg_replication_origin_create",
    "pg_replication_origin_drop",
    "pg_replication_origin_session_setup",
    "pg_stat_file",
    "pg_terminate_backend",
    "pg_try_advisory_lock",
    "pg_try_advisory_lock_shared",
    "pg_try_advisory_xact_lock",
    "pg_try_advisory_xact_lock_shared",
];

/// The volatile ones that change nothing: what they give is different each
/// time, or they tell how the server is.
fn postgres_harmless(name: &str) -> bool {
    postgres_tells(name)
        || name.starts_with("pgstat")
        || name.starts_with("uuid_generate_")
        || [
            "random",
            "random_normal",
            "setseed",
            "normal_rand",
            "array_sample",
            "array_shuffle",
            "clock_timestamp",
            "timeofday",
            "gen_random_uuid",
            "gen_random_bytes",
            "gen_salt",
            "uuidv4",
            "uuidv7",
            "currval",
            "lastval",
            "current_query",
            "currtid2",
            "txid_status",
            "pgrowlocks",
        ]
        .contains(&name)
}

/// The functions of PostgreSQL's administration that only tell something: any
/// other `pg_…` is refused, for the servers add some that act.
fn postgres_tells(name: &str) -> bool {
    [
        "pg_get_",
        "pg_size_",
        "pg_stat_get_",
        "pg_describe_",
        "pg_identify_",
        "pg_last_",
        "pg_partition_",
        "pg_tablespace_",
        "pg_timezone_",
        "pg_collation_",
        "pg_input_",
    ]
    .iter()
    .any(|with| name.starts_with(with))
        || name.ends_with("_is_visible")
        || [
            "pg_typeof",
            // Views too, of the same name.
            "pg_stat_statements",
            "pg_stat_statements_info",
            "pg_hba_file_rules",
            "pg_ident_file_mappings",
            "pg_sequence_last_value",
            "pg_xact_status",
            "pg_sleep",
            "pg_sleep_for",
            "pg_sleep_until",
            "pg_backend_pid",
            "pg_blocking_pids",
            "pg_safe_snapshot_blocking_pids",
            "pg_column_size",
            "pg_column_compression",
            "pg_column_toast_chunk_id",
            "pg_database_size",
            "pg_indexes_size",
            "pg_relation_size",
            "pg_relation_filenode",
            "pg_relation_filepath",
            "pg_table_size",
            "pg_total_relation_size",
            "pg_has_role",
            "pg_is_in_recovery",
            "pg_is_wal_replay_paused",
            "pg_is_other_temp_schema",
            "pg_my_temp_schema",
            "pg_postmaster_start_time",
            "pg_conf_load_time",
            "pg_current_wal_lsn",
            "pg_current_wal_insert_lsn",
            "pg_current_wal_flush_lsn",
            "pg_current_snapshot",
            "pg_wal_lsn_diff",
            "pg_walfile_name",
            "pg_char_to_encoding",
            "pg_encoding_to_char",
            "pg_client_encoding",
            "pg_index_column_has_property",
            "pg_index_has_property",
            "pg_indexam_has_property",
            "pg_options_to_table",
            "pg_basetype",
            "pg_lock_status",
            "pg_trigger_depth",
        ]
        .contains(&name)
}
