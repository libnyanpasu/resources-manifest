import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import {
  diffChanged,
  latest,
  readDirectory,
  readTree,
  stage,
  FILES,
  SIGNATURE,
  MANIFEST,
} from "./branch.ts";

test("publish an orphan and compare subsequent raw Git trees", (t) => {
  const cwd = mkdtempSync(join(tmpdir(), "manifest-test-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const git = (...args: string[]) =>
    execFileSync("git", args, { cwd, encoding: "utf8" }).trim();
  git("init", "--quiet");
  git("init", "--bare", "--quiet", "remote.git");
  git("remote", "add", "origin", join(cwd, "remote.git"));
  assert.equal(latest(cwd), undefined);
  const directory = mkdtempSync(join(cwd, "input-"));
  for (const file of FILES)
    if (file !== SIGNATURE) writeFileSync(join(directory, file), "test\r\n");
  assert.throws(() => readDirectory(directory, true), /resources.json.minisig/);
  writeFileSync(join(directory, SIGNATURE), "test signature");
  const files = readDirectory(directory, true);
  const first = stage(cwd, files, undefined);
  assert.equal(first.changed, true);
  assert.deepEqual(readTree(cwd, first.tree), files);
  for (const mode of ["120000", "100755"]) {
    const tree = execFileSync("git", ["mktree"], {
      cwd,
      encoding: "utf8",
      input: git("ls-tree", first.tree).replace("100644", mode) + "\n",
    }).trim();
    assert.throws(() => readTree(cwd, tree), /regular non-executable/);
  }
  const commit = git(
    "-c",
    "user.name=test",
    "-c",
    "user.email=test@example.org",
    "commit-tree",
    first.tree,
    "-m",
    "initial",
  );
  git("push", "--quiet", "origin", commit + ":refs/heads/manifest");
  assert.equal(latest(cwd), commit);
  assert.equal(stage(cwd, files, commit).changed, false);

  files[MANIFEST] = Buffer.from("different");
  const second = stage(cwd, files, commit);
  assert.equal(second.changed, true);
  assert.deepEqual(readTree(cwd, second.tree), files);
  writeFileSync(join(directory, "extra"), "x");
  assert.throws(() => readDirectory(directory, true), /expected exactly/);
  files[MANIFEST] = Buffer.alloc(2 * 1024 * 1024 + 1);
  assert.throws(() => stage(cwd, files, commit), /invalid size/);
  git("remote", "remove", "origin");
  assert.throws(() => latest(cwd), /lookup failed/);
});

test("diff accepts only changed and unchanged statuses", () => {
  assert.equal(diffChanged(0), false);
  assert.equal(diffChanged(1), true);
  for (const status of [2, 128, null])
    assert.throws(() => diffChanged(status), /git diff failed/);
});
