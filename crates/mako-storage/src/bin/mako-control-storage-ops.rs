use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
};

use mako_storage::{
    CONTROL_MIGRATION_FORMAT_VERSION, ControlMigrationPlan, inspect_control_rocks_checkpoint,
    inspect_control_sqlite, migrate_control_rocks_to_sqlite, write_control_checkpoint_fence,
};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("control storage operation failed: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let (command, arguments) = parse_arguments()?;
    match command.as_str() {
        "plan-migration" => plan_migration(&arguments),
        "fence-checkpoint" => fence_checkpoint(&arguments),
        "inspect-rocks" => inspect_rocks(&arguments),
        "inspect-sqlite" => inspect_sqlite(&arguments),
        "migrate" => migrate(&arguments),
        _ => Err("expected plan-migration, fence-checkpoint, inspect-rocks, inspect-sqlite, or migrate; backup/restore is retired".into()),
    }
}

fn plan_migration(arguments: &BTreeMap<String, String>) -> Result<(), String> {
    let plan = migration_plan(arguments)?;
    let output = absolute(arguments, "output")?;
    write_json_new(&output, &plan)?;
    println!(
        "migration plan={} format={} source={} temporary={} target={} identity={} release={} configuration={}",
        output.display(),
        plan.format_version,
        plan.source_checkpoint.display(),
        plan.temporary_target.display(),
        plan.final_target.display(),
        plan.database_identity,
        plan.expected_release_sha256,
        plan.expected_configuration_sha256,
    );
    Ok(())
}

fn fence_checkpoint(arguments: &BTreeMap<String, String>) -> Result<(), String> {
    require_confirmation(arguments, "FENCE_CONTROL_CHECKPOINT")?;
    let source = absolute(arguments, "source-checkpoint")?;
    let digest = required(arguments, "source-sha256")?;
    write_control_checkpoint_fence(&source, digest).map_err(safe_error)?;
    println!(
        "control checkpoint fenced: source={} digest={digest}",
        source.display()
    );
    Ok(())
}

fn inspect_rocks(arguments: &BTreeMap<String, String>) -> Result<(), String> {
    let source = absolute(arguments, "source-checkpoint")?;
    let inventory = inspect_control_rocks_checkpoint(&source).map_err(safe_error)?;
    print_inventory("rocks-checkpoint", &inventory);
    Ok(())
}

fn inspect_sqlite(arguments: &BTreeMap<String, String>) -> Result<(), String> {
    let database = absolute(arguments, "database")?;
    let identity = required(arguments, "identity")?;
    let inventory = inspect_control_sqlite(&database, identity).map_err(safe_error)?;
    print_inventory("control-sqlite", &inventory);
    Ok(())
}

fn migrate(arguments: &BTreeMap<String, String>) -> Result<(), String> {
    require_confirmation(arguments, "MIGRATE_CONTROL_TO_SQLITE")?;
    let plan_path = absolute(arguments, "plan")?;
    let plan: ControlMigrationPlan = read_json(&plan_path)?;
    let receipt = migrate_control_rocks_to_sqlite(&plan).map_err(safe_error)?;
    println!(
        "migration complete: records={} checksum={} schema={} receipt={} target={}",
        receipt.target.record_count,
        receipt.target.framed_blake3,
        receipt.database_format_version,
        plan.receipt_path.display(),
        plan.final_target.display(),
    );
    Ok(())
}

fn migration_plan(arguments: &BTreeMap<String, String>) -> Result<ControlMigrationPlan, String> {
    Ok(ControlMigrationPlan {
        format_version: CONTROL_MIGRATION_FORMAT_VERSION,
        source_checkpoint: absolute(arguments, "source-checkpoint")?,
        temporary_target: absolute(arguments, "temporary-target")?,
        final_target: absolute(arguments, "final-target")?,
        lock_path: absolute(arguments, "lock-path")?,
        receipt_path: absolute(arguments, "receipt")?,
        database_identity: required(arguments, "identity")?.to_owned(),
        expected_release_sha256: required(arguments, "release-sha256")?.to_owned(),
        expected_configuration_sha256: required(arguments, "configuration-sha256")?.to_owned(),
        source_checkpoint_sha256: required(arguments, "source-sha256")?.to_owned(),
    })
}

fn parse_arguments() -> Result<(String, BTreeMap<String, String>), String> {
    let mut values = std::env::args().skip(1);
    let command = values
        .next()
        .ok_or_else(|| "a command is required".to_string())?;
    let mut arguments = BTreeMap::new();
    while let Some(argument) = values.next() {
        let raw = argument
            .strip_prefix("--")
            .ok_or_else(|| "arguments must use --name value".to_string())?;
        if let Some((name, value)) = raw.split_once('=') {
            if name.is_empty() || value.is_empty() {
                return Err("arguments must use --name=value with non-empty values".to_string());
            }
            if arguments
                .insert(name.to_owned(), value.to_owned())
                .is_some()
            {
                return Err(format!("--{name} cannot be repeated"));
            }
            continue;
        }
        let name = raw;
        if name == "dry-run" {
            arguments.insert(name.to_owned(), "true".into());
            continue;
        }
        let value = values
            .next()
            .ok_or_else(|| format!("--{name} requires a value"))?;
        if arguments.insert(name.to_owned(), value).is_some() {
            return Err(format!("--{name} cannot be repeated"));
        }
    }
    Ok((command, arguments))
}

fn required<'a>(arguments: &'a BTreeMap<String, String>, name: &str) -> Result<&'a str, String> {
    arguments
        .get(name)
        .map(String::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("--{name} is required"))
}

fn absolute(arguments: &BTreeMap<String, String>, name: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(required(arguments, name)?);
    if !path.is_absolute() {
        return Err(format!("--{name} must be absolute"));
    }
    Ok(path)
}

fn require_confirmation(arguments: &BTreeMap<String, String>, action: &str) -> Result<(), String> {
    if required(arguments, "confirm")? != action {
        return Err(format!("--confirm must equal {action}"));
    }
    Ok(())
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let bytes = fs::read(path).map_err(|_| "JSON input could not be read".to_string())?;
    serde_json::from_slice(&bytes).map_err(|_| "JSON input is invalid".to_string())
}

fn write_json_new<T: serde::Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|_| "output directory could not be created".to_string())?;
    }
    let bytes =
        serde_json::to_vec_pretty(value).map_err(|_| "output could not be encoded".to_string())?;
    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    use std::io::Write;
    let mut file = options
        .open(path)
        .map_err(|_| "output already exists or cannot be created".to_string())?;
    file.write_all(&bytes)
        .and_then(|()| file.sync_all())
        .map_err(|_| "output could not be synchronized".to_string())
}

fn print_inventory(label: &str, inventory: &mako_storage::KvInventory) {
    let prefixes = serde_json::to_string(&inventory.prefix_counts)
        .unwrap_or_else(|_| "{\"inventory\":\"unavailable\"}".to_owned());
    println!(
        "inventory={} records={} checksum={} prefixes={}",
        label, inventory.record_count, inventory.framed_blake3, prefixes,
    );
}

fn safe_error(error: mako_storage::StorageError) -> String {
    format!(
        "class={:?} operation={} retryable={} detail={}",
        error.kind, error.operation, error.retryable, error.message
    )
}
