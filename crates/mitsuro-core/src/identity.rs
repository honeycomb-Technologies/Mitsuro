//! Canonical Mitsuro identity constants and environment helpers.

use std::ffi::OsString;

pub const CONFIG_DIR_NAME: &str = ".mitsuro";
pub const DATABASE_FILE_NAME: &str = "mitsuro.db";
pub const HIVE_DIR_NAME: &str = "hive";
pub const HIVE_SOCKET_FILE_NAME: &str = "hive.sock";
pub const HIVE_KEY_FILE_NAME: &str = "hive-ipc.key";
pub const AGENT_EXTENSION_MANIFEST_FILE_NAME: &str = "mitsuro-extension.json";
pub const ENV_PREFIX: &str = "MITSURO_";
pub const HIVE_ENV_PREFIX: &str = "MITSURO_HIVE_";
pub const EXTENSION_ID_ENV: &str = "MITSURO_EXTENSION_ID";
pub const EXTENSION_DIR_ENV: &str = "MITSURO_EXTENSION_DIR";
pub const EXTENSION_STATE_DIR_ENV: &str = "MITSURO_EXTENSION_STATE_DIR";
pub const WORKING_DIR_ENV: &str = "MITSURO_WORKING_DIR";

/// Read a canonical Mitsuro environment variable.
pub fn env_var(name: &str) -> Result<String, std::env::VarError> {
    std::env::var(name)
}

/// Read a canonical Mitsuro environment variable as an [`OsString`].
pub fn env_var_os(name: &str) -> Option<OsString> {
    std::env::var_os(name)
}
