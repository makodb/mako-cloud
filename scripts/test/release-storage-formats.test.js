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
