import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, readFileSync, writeFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { test } from "node:test";
const source = readFileSync(
  new URL("../../infra/ansible/roles/runtime/files/mako-release", import.meta.url),
  "utf8",
);
const check = source.match(/^require_active_rocks_formats\(\) \{[\s\S]*?^\}/mu)[0];
for (const [formats, active, success] of [
  [[1], 1, true],
  [[2], 2, true],
  [[1], 2, false],
  [[2], 1, false],
  [[2], 3, false],
  [[3], 1, false],
  [[3], 2, false],
  [[3], 3, true],
  [[3], 4, false],
  [[2], null, false],
]) {
  test(`release ${formats} with active format ${active} is ${success ? "accepted" : "rejected"}`, () => {
    const root = mkdtempSync(join(tmpdir(), "mako-release-format-"));
    try {
      mkdirSync(join(root, "data-plane"));
      writeFileSync(
        join(root, "manifest.json"),
        JSON.stringify({ storageCompatibility: { tenantRocksDb: formats } }),
      );
      if (active !== null)
        writeFileSync(
          join(root, "data-plane/mako-volume.json"),
          JSON.stringify({ database_format_version: active }),
        );
      const result = spawnSync(
        "bash",
        [
          "-c",
          `set -e\n${check}\nrequire_active_rocks_formats "$1/manifest.json" "$1"`,
          "test",
          root,
        ],
        { encoding: "utf8" },
      );
      assert.equal(result.status === 0, success, result.stderr);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
}

const operations = readFileSync(
  new URL("../../infra/ansible/roles/runtime/files/mako-release-operation", import.meta.url),
  "utf8",
);
const preflight = operations.match(/^require_safe_storage\(\) \{[\s\S]*?^\}/mu)[0];
const fenced = operations.match(/^require_fenced_storage\(\) \{[\s\S]*?^\}/mu)[0];

function checkBeforeStorageCommand(root) {
  return spawnSync(
    "bash",
    [
      "-c",
      `set -eu
root=$1
rocks_components=(data-plane)
storage_path() { printf %s "$root"; }
database_id() { printf %s fixture; }
would_run() { exit 99; }
${preflight.replaceAll("/usr/sbin/runuser", "would_run")}
require_safe_storage unused unused`,
      "test",
      root,
    ],
    { encoding: "utf8" },
  );
}

test("release refuses legacy volumes before executing a storage command", () => {
  const root = mkdtempSync(join(tmpdir(), "mako-release-legacy-"));
  try {
    const marker = join(root, "mako-volume.json");
    for (const format of [1, 2]) {
      const original = JSON.stringify({ state: "active", database_format_version: format });
      writeFileSync(marker, original);
      const result = checkBeforeStorageCommand(root);
      assert.equal(result.status, 1);
      assert.match(result.stderr, /unsupported storage format/u);
      assert.equal(readFileSync(marker, "utf8"), original);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("release preflight requires the image, recovery state and journal together", () => {
  const root = mkdtempSync(join(tmpdir(), "mako-release-incomplete-"));
  try {
    writeFileSync(
      join(root, "mako-volume.json"),
      JSON.stringify({ state: "provisioned", database_format_version: 3 }),
    );
    mkdirSync(join(root, "data"));
    mkdirSync(join(root, "data.mako/node/log"), { recursive: true });
    for (const name of [
      "data/CURRENT",
      "data/IDENTITY",
      "data.mako/node/log/FORMAT",
      "data.mako/CURRENT",
    ]) {
      const result = checkBeforeStorageCommand(root);
      assert.equal(result.status, 1);
      assert.match(result.stderr, /empty or incomplete storage path/u);
      writeFileSync(join(root, name), "present");
    }
    // Reaching the first simulated command proves the complete set is accepted.
    assert.equal(checkBeforeStorageCommand(root).status, 99);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("release selection requires every volume to stay fenced in format 3", () => {
  const root = mkdtempSync(join(tmpdir(), "mako-release-fenced-"));
  try {
    for (const name of ["data-plane", "edge-gateway", "telemetry-query"]) {
      mkdirSync(join(root, name));
      writeFileSync(
        join(root, name, "mako-volume.json"),
        JSON.stringify({ state: "fenced", database_format_version: 3 }),
      );
    }
    for (const [format, state, ok] of [
      [3, "fenced", true],
      [3, "active", false],
      [2, "fenced", false],
    ]) {
      writeFileSync(
        join(root, "telemetry-query/mako-volume.json"),
        JSON.stringify({ state, database_format_version: format }),
      );
      const result = spawnSync(
        "bash",
        [
          "-c",
          `set -eu
root=$1
rocks_components=(data-plane edge-gateway telemetry-query)
storage_path() { printf '%s/%s' "$root" "$1"; }
${fenced}
require_fenced_storage`,
          "test",
          root,
        ],
        { encoding: "utf8" },
      );
      assert.equal(result.status === 0, ok, result.stderr);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
