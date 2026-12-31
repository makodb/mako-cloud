// Run the actual upgrade/rollback controller and CLI dispatch with fake host
// commands and private release paths. No guest services or databases are used.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";

const role = resolve(import.meta.dirname, "../../infra/ansible/roles/runtime");
const source = readFileSync(join(role, "files/mako-release-operation"), "utf8");
function definition(name) {
  const body = source.match(new RegExp(`^${name}\\(\\) [({][\\s\\S]*?^[)}]`, "mu"))?.[0];
  assert.ok(body, `missing production function ${name}`);
  return body;
}
const timers = [
  "mako-checkpoint-backup@data-plane.timer",
  "mako-checkpoint-backup@control-plane.timer",
];
const backupUnits = [
  ...timers,
  ...["data-plane", "control-plane"].flatMap((component) => [
    `mako-checkpoint-backup@${component}.service`,
    `mako-checkpoint-backup-orchestrator@${component}.service`,
  ]),
];
const services = [
  "mako-data-plane",
  "mako-control-plane",
  "mako-edge-gateway",
  "mako-telemetry-query",
];
const current = "1".repeat(64);
const target = "2".repeat(64);
const unit = readFileSync(join(role, "templates/mako-service.service.j2"), "utf8");
const unitLimit = Number(unit.match(/^LimitNOFILE=(\d+)$/mu)[1]);
// Exercise the full unit limit where permitted, and a real raise on capped CI hosts.
const hard = spawnSync("bash", ["-c", "ulimit -Hn"], { encoding: "utf8" }).stdout.trim();
const testLimit = hard === "unlimited" ? unitLimit : Math.min(unitLimit, Number(hard));
const rocks = services.filter((name) => name !== "mako-control-plane");

function runSwitch(
  kind,
  {
    enabled = {},
    active = {},
    load = {},
    failStorage = false,
    failReadiness = false,
    lowHardLimit = false,
    resetLimit = false,
    limits = {},
    extra = [],
  } = {},
) {
  const root = mkdtempSync(join(tmpdir(), "mako-release-no-backups-"));
  try {
    // Node raises its own soft limit on startup. Use Bash on both sides of
    // the identity switch so the fake database reports the inherited limit.
    writeFileSync(
      join(root, "setpriv"),
      `#!/usr/bin/env bash
set -eu
[[ $1 == --reuid && $3 == --regid && $2 == "$4" && $5 == --init-groups && $6 == --reset-env && $7 == -- ]]
export USER=$2
shift 7
if [[ $1 == /usr/bin/touch ]]; then
  [[ $USER == mako-control-plane && $3 == "$MAKO_TEST_ROOT/control.lock" ]]
fi
${resetLimit ? "ulimit -Sn 1024" : ""}
exec "$@"
`,
      { mode: 0o755 },
    );
    const storage = `#!/usr/bin/env bash
set -eu
printf '{"command":"storage","args":["%s","%s","%s","%s"]}\\n' "$USER" "$1" "$(ulimit -Sn)" "$(umask)" >> "$MAKO_TEST_ROOT/calls.jsonl"
if [[ $USER == mako-data-plane ]]; then
  if [[ $1 == provision ]]; then
    "$MAKO_TEST_EVENT" storage-compatible
    [[ "$MAKO_TEST_FAIL_STORAGE" != true ]]
  else
    "$MAKO_TEST_EVENT" "$1"
  fi
fi
`;
    for (const release of [`releases/${current}`, `releases/${target}`, "current"]) {
      const directory = join(root, release, "bin");
      mkdirSync(directory, { recursive: true });
      for (const binary of ["mako-storage-ops", "mako-control-storage-ops"]) {
        writeFileSync(join(directory, binary), storage, { mode: 0o755 });
      }
    }
    writeFileSync(join(root, "control.sqlite3"), "");
    const lock = join(root, "control.lock");
    if (kind === "rollback") writeFileSync(lock, "existing", { mode: 0o600 });
    for (const service of rocks) {
      const volume = join(root, service);
      mkdirSync(join(volume, "data"), { recursive: true });
      mkdirSync(join(volume, "data.mako/node/log"), { recursive: true });
      for (const file of [
        "data/CURRENT",
        "data/IDENTITY",
        "data.mako/CURRENT",
        "data.mako/node/log/FORMAT",
      ])
        writeFileSync(join(volume, file), "present");
      writeFileSync(
        join(volume, "mako-volume.json"),
        '{"database_format_version":3,"state":"active"}',
      );
    }
    writeFileSync(join(root, "calls.jsonl"), "");
    const shim = `#!/usr/bin/env node
const fs = require("node:fs");
const path = require("node:path");
const command = path.basename(process.argv[1]);
const args = process.argv.slice(2);
fs.appendFileSync(process.env.MAKO_TEST_ROOT + "/calls.jsonl", JSON.stringify({command, args}) + "\\n");
if (command === "systemctl") {
  if (args[0] === "show" && args[1] === "--property=LimitNOFILESoft" && args[2] === "--value") {
    const limit = JSON.parse(process.env.MAKO_TEST_LIMITS)[args.at(-1)];
    process.stdout.write((limit ?? ${testLimit}) + "\\n");
    process.exit(0);
  }
  if (args[0] === "show") {
    const state = JSON.parse(process.env.MAKO_TEST_LOAD)[args.at(-1)] ?? "loaded";
    process.stdout.write(state + "\\n");
    process.exit(0);
  }
  if (args[0] === "stop" && JSON.parse(process.env.MAKO_TEST_LOAD)[args.at(-1)] === "not-found") process.exit(5);
  if (args[0] === "is-enabled") {
    const state = JSON.parse(process.env.MAKO_TEST_ENABLED)[args.at(-1)] ?? "disabled";
    process.stdout.write(state + "\\n");
    process.exit(state === "enabled" ? 0 : 1);
  }
  if (args[0] === "is-active") {
    const state = JSON.parse(process.env.MAKO_TEST_ACTIVE)[args.at(-1)] ?? "inactive";
    process.stdout.write(state + "\\n");
    process.exit(state === "active" ? 0 : 3);
  }
  if (["start", "restart", "enable"].includes(args[0]) && args.some(a => a.includes("backup"))) process.exit(90);
}
if (command === "install") fs.mkdirSync(args.at(-1), {recursive:true});
`;
    const env = {
      ...process.env,
      MAKO_TEST_ROOT: root,
      MAKO_TEST_ENABLED: JSON.stringify(enabled),
      MAKO_TEST_LOAD: JSON.stringify(load),
      MAKO_TEST_ACTIVE: JSON.stringify(active),
      MAKO_TEST_FAIL_STORAGE: String(failStorage),
      MAKO_TEST_FAIL_READINESS: String(failReadiness),
      MAKO_TEST_LIMITS: JSON.stringify(limits),
    };
    let controller = [
      "usage",
      "require_storage_limits",
      "run_storage",
      "database_id",
      "inspect",
      "require_safe_storage",
      "transition_storage",
      "backup_unit_absent",
      "stop_backup_timers",
      "require_backups_disabled",
      "record_operation",
      "switch_release",
    ]
      .map(definition)
      .join("\n");
    for (const [command, hostPath] of Object.entries({
      systemctl: "/usr/bin/systemctl",
      release: "/usr/local/sbin/mako-release",
      runuser: "/usr/sbin/runuser",
      install: "/usr/bin/install",
      chown: "/usr/bin/chown",
      event: "/unused/event",
    })) {
      const file = join(root, command);
      writeFileSync(file, shim, { mode: 0o755 });
      const name = `MAKO_TEST_${command.toUpperCase()}`;
      env[name] = file;
      controller = controller.replaceAll(hostPath, `"$${name}"`);
    }
    controller = controller.replaceAll(
      "/run/mako-release-operation.lock",
      '"$MAKO_TEST_ROOT/release.lock"',
    );
    controller = controller.replaceAll("/usr/bin/setpriv", '"$MAKO_TEST_ROOT/setpriv"');
    const script = join(root, "operation.sh");
    writeFileSync(
      script,
      `${source.slice(0, source.indexOf("usage()"))}
ulimit -Sn 1024
${lowHardLimit ? "ulimit -Hn 1024" : ""}
release_root="$MAKO_TEST_ROOT"
operation_root="$MAKO_TEST_ROOT/operations"
configuration_snapshot_root="$MAKO_TEST_ROOT/configuration"
control_lock="$MAKO_TEST_ROOT/control.lock"
control_database="$MAKO_TEST_ROOT/control.sqlite3"
control_identity=test-control
release_state() { echo '{}'; }
storage_path() { printf '%s/mako-%s' "$MAKO_TEST_ROOT" "$1"; }
selected_release() { printf '%s' '${current}'; }
last_known_good() { printf '%s' '${target}'; }
validate_configuration_snapshot() { "$MAKO_TEST_EVENT" validate-configuration; }
snapshot_current_configuration() { "$MAKO_TEST_EVENT" snapshot-configuration; }
restore_release_configuration() { "$MAKO_TEST_EVENT" restore-configuration; }
require_fenced_storage() { "$MAKO_TEST_EVENT" verify-fenced-format; }
install_release_runtime_worker() { "$MAKO_TEST_EVENT" runtime-worker; }
wait_for_readiness() { "$MAKO_TEST_EVENT" readiness; [[ "$MAKO_TEST_FAIL_READINESS" != true ]]; }
prune_releases() { "$MAKO_TEST_EVENT" prune; }
${controller}
${source.slice(source.indexOf("command_name="))}
`,
    );
    const result = spawnSync(
      "bash",
      kind === "inspect"
        ? [script, kind]
        : [script, kind, target, `--confirm=${kind.toUpperCase()}_RELEASE:${target}`, ...extra],
      { encoding: "utf8", env },
    );
    const calls = readFileSync(join(root, "calls.jsonl"), "utf8")
      .trim()
      .split("\n")
      .filter(Boolean)
      .map(JSON.parse);
    const operations = calls.some(({ command }) => command === "install")
      ? readdirSync(join(root, "operations"))
          .filter((name) => name.endsWith(".json"))
          .map((name) => JSON.parse(readFileSync(join(root, "operations", name), "utf8")))
      : [];
    if (operations.length > 0) {
      assert.equal(statSync(lock).mode & 0o777, 0o600);
      assert.equal(readFileSync(lock, "utf8"), kind === "rollback" ? "existing" : "");
    }
    return { result, calls, operations };
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

function assertNoBackupStarts(calls) {
  assert.deepEqual(
    calls.filter(
      ({ command, args }) =>
        command === "systemctl" &&
        ["start", "restart", "enable"].includes(args[0]) &&
        args.some((arg) => arg.includes("backup")),
    ),
    [],
  );
}

function storageCalls(calls) {
  return calls.filter(({ command }) => command === "storage").map(({ args }) => args);
}

function limitFailure(kind, options) {
  const { result, calls, operations } = runSwitch(kind, options);
  assert.equal(result.status, 1, result.stderr);
  assert.ok(calls.length > 0);
  for (const { command, args } of calls) {
    assert.equal(command, "systemctl");
    assert.deepEqual(args.slice(0, 2), ["show", "--property=LimitNOFILESoft"]);
  }
  assert.deepEqual(operations, []);
  return result.stderr;
}

const controlCheck = ["mako-control-plane", "inspect-sqlite", String(testLimit), "0077"];

test("inspect checks SQLite as its owner with the unit's open-file limit", () => {
  const { result, calls } = runSwitch("inspect", { active: { "caddy.service": "active" } });
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(storageCalls(calls), [controlCheck]);
  const { publicAdmission, storage } = JSON.parse(result.stdout);
  assert.equal(publicAdmission.caddyActive, "active");
  assert.equal(storage.find((s) => s.engine === "sqlite").state, "active");
});

for (const kind of ["upgrade", "rollback", "inspect"]) {
  test(`${kind} refuses a low hard limit before the first stop or database command`, () => {
    const error = limitFailure(kind, {
      lowHardLimit: true,
      limits: { "mako-data-plane.service": unitLimit },
    });
    assert.ok(error.includes(`open-file limit to ${unitLimit} for mako-data-plane.service`));
    assert.match(error, /hard limit 1024/u);
  });
}

test("an unreadable limit on the last service fails before any stop", () => {
  const error = limitFailure("upgrade", { limits: { "mako-telemetry-query.service": "" } });
  assert.match(error, /LimitNOFILESoft.*mako-telemetry-query.service/u);
});

test("a limit reset during the user switch fails before any stop", () => {
  const error = limitFailure("upgrade", { resetLimit: true });
  assert.match(error, /open-file limit for mako-data-plane is 1024 after switching user/u);
});

for (const kind of ["upgrade", "rollback"]) {
  test(`${kind} with ordinary arguments creates no backup and leaves schedules stopped`, () => {
    const { result, calls, operations } = runSwitch(kind);
    assert.equal(result.status, 0, result.stderr);
    assertNoBackupStarts(calls);
    assert.ok(testLimit > 1024);
    const onRocks = (operation) =>
      rocks.map((name) => [name, operation, String(testLimit), "0077"]);
    assert.deepEqual(storageCalls(calls), [
      ...onRocks("provision"),
      controlCheck,
      controlCheck,
      ...onRocks("fence"),
      ...onRocks("activate"),
    ]);
    assert.deepEqual(
      calls
        .filter(({ command, args }) => command === "systemctl" && args[0] === "start")
        .flatMap(({ args }) => args.slice(1)),
      services.map((name) => `${name}.service`),
    );
    assert.deepEqual(
      calls.filter(({ command }) => command === "event").map(({ args }) => args[0]),
      [
        "storage-compatible",
        ...(kind === "rollback" ? ["validate-configuration"] : []),
        "snapshot-configuration",
        "fence",
        "verify-fenced-format",
        ...(kind === "rollback" ? ["restore-configuration"] : []),
        "runtime-worker",
        "activate",
        "readiness",
        "prune",
      ],
    );
    assert.equal(operations.length, 1);
    assert.equal(operations[0].kind, kind);
    assert.equal(operations[0].checkpointVerified, false);
    assert.equal(operations[0].checkpointSkipped, true);
    assert.equal(operations[0].checkpointPolicy, "disabled-for-deployments");
    assert.equal(operations[0].storageFencedBeforeSelection, true);
  });
}

for (const timer of timers) {
  for (const state of ["enabled", "unknown"]) {
    test(`deployment refuses ${state} ${timer}`, () => {
      const { result, calls, operations } = runSwitch("upgrade", { enabled: { [timer]: state } });
      assert.notEqual(result.status, 0);
      assertNoBackupStarts(calls);
      assert.equal(
        calls.some(({ command, args }) => command === "release" && args[0] === "select"),
        false,
      );
      assert.deepEqual(operations, []);
    });
  }
}
for (const unit of backupUnits) {
  test(`deployment refuses a running backup unit: ${unit}`, () => {
    const { result, calls, operations } = runSwitch("upgrade", { active: { [unit]: "active" } });
    assert.notEqual(result.status, 0);
    assertNoBackupStarts(calls);
    assert.equal(
      calls.some(({ command, args }) => command === "release" && args[0] === "select"),
      false,
    );
    assert.deepEqual(operations, []);
  });
}
for (const option of ["failStorage", "failReadiness"]) {
  test(`${option} still prevents a successful deployment without checkpoints`, () => {
    const { result, calls, operations } = runSwitch("upgrade", { [option]: true });
    assert.notEqual(result.status, 0);
    assertNoBackupStarts(calls);
    assert.deepEqual(operations, []);
  });
}
test("deployment has no per-run checkpoint option", () => {
  for (const option of ["--skip-checkpoints", "--backup"]) {
    const { result, calls } = runSwitch("upgrade", { extra: [option] });
    assert.equal(result.status, 2);
    assert.deepEqual(calls, []);
  }
});

for (const state of ["masked", "not-found"]) {
  test(`deployment accepts retired backup units: ${state}`, () => {
    const { result, calls } = runSwitch("upgrade", {
      enabled: Object.fromEntries(timers.map((unit) => [unit, state])),
      load: Object.fromEntries(
        backupUnits.map((unit) => [unit, state === "not-found" ? state : "loaded"]),
      ),
    });
    assert.equal(result.status, 0, result.stderr);
    assertNoBackupStarts(calls);
    if (state === "not-found")
      assert.equal(
        calls.some(
          ({ command, args }) =>
            command === "systemctl" &&
            args[0] === "stop" &&
            args.some((arg) => arg.includes("backup")),
        ),
        false,
      );
  });
}
