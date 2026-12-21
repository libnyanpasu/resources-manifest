import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  copyFileSync,
  cpSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import { config, summarize } from "@manifest/generator/publication";
import type { ManifestSnapshot, ResourceChecksum } from "@manifest/metadata";
import { compileManifest } from "@manifest/runtime";

import { root } from "../shared/repo-paths.ts";
import {
  latest,
  MANIFEST,
  SIGNATURE,
  SNAPSHOT,
  SUMMARY,
  readTree,
} from "./branch.ts";
import { addToSite, probeSite } from "./site.ts";
import { verifyBundle } from "./verify.ts";

const keys = join(root, "conformance/fixtures/signature");
const now = "2026-12-01T00:00:00Z";

function candidate(dir: string, digest: ResourceChecksum) {
  const snapshot: ManifestSnapshot = { observed_at: now, resources: {} };
  for (const [id, resource] of Object.entries(config.template.resources)) {
    const names = new Set(
      resource.variants.flatMap((variant) =>
        Object.values(variant.artifacts).map((item) =>
          item.artifact.replaceAll("{version}", "v1"),
        ),
      ),
    );
    const assets = [...names].map((name, index) => ({
      id: String(index + 1),
      name,
      digest,
      updated_at: now,
    }));
    snapshot.resources[id] = {};
    for (const [name, source] of Object.entries(resource.releases)) {
      const tag = source.type === "history" ? "v1" : source.tag;
      const release = {
        tag,
        id: "1",
        url:
          "https://api.github.com/repos/" +
          resource.source!.owner +
          "/" +
          resource.source!.repo +
          "/releases/1",
        assets,
      };
      snapshot.resources[id]![name] =
        source.type === "history"
          ? { type: "history", releases: [release] }
          : { type: "tag", release, version: "v1" };
    }
  }
  const manifest = compileManifest(config.template, snapshot, now);
  writeFileSync(join(dir, MANIFEST), JSON.stringify(manifest, null, 2) + "\n");
  writeFileSync(join(dir, SNAPSHOT), JSON.stringify(snapshot, null, 2) + "\n");
  writeFileSync(join(dir, SUMMARY), summarize(manifest));
}

test("isolated signer and push bind raw bytes, policy and the production template", async (t) => {
  const cwd = mkdtempSync(join(tmpdir(), "publisher-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const dir = join(cwd, "candidate");
  mkdirSync(dir);
  const tools = join(cwd, "tools");
  cpSync(join(root, "target/publisher"), tools, { recursive: true });
  copyFileSync(join(keys, "b.pub"), join(tools, "manifest.pub"));
  const pub = readFileSync(join(tools, "manifest.pub"), "utf8");
  const git = (...args: string[]) =>
    execFileSync("git", args, { cwd, encoding: "utf8" }).trim();
  git("init", "--quiet");
  git("init", "--bare", "--quiet", "remote.git");
  git("remote", "add", "origin", join(cwd, "remote.git"));
  git("config", "user.name", "test");
  git("config", "user.email", "test@example.org");
  const run = (operation: "sign" | "push", error?: RegExp) => {
    const result = spawnSync(
      process.execPath,
      [join(tools, "bin/publisher.mjs"), operation, dir],
      {
        cwd,
        encoding: "utf8",
        env: {
          ...process.env,
          MANIFEST_PUSH_TOKEN: undefined,
          MANIFEST_SIGNING_PASSPHRASE: undefined,
          MANIFEST_SIGNING_KEY:
            operation === "sign"
              ? readFileSync(join(keys, "b.key"), "utf8")
              : undefined,
        },
      },
    );
    if (error) {
      assert.notEqual(result.status, 0);
      assert.match(result.stderr, error);
    } else assert.equal(result.status, 0, result.stderr);
  };

  const pinned = join(tools, "manifest.pub");
  const site = () => mkdtempSync(join(cwd, "dist-"));
  assert.equal(addToSite(cwd, site(), pinned), undefined);

  candidate(dir, "md5:00000000000000000000000000000000");
  run("sign", /rejected for installation/);
  candidate(dir, ("sha256:" + "ab".repeat(32)) as ResourceChecksum);
  run("push", /expected exactly/);
  const snapshotPath = join(dir, SNAPSHOT);
  const snapshot = readFileSync(snapshotPath, "utf8");
  writeFileSync(
    snapshotPath,
    snapshot.replace("api.github.com", "example.org"),
  );
  run("sign", /unexpected release source/);
  writeFileSync(snapshotPath, snapshot);
  const path = join(dir, MANIFEST);
  const good = readFileSync(path);
  writeFileSync(path, Buffer.concat([good, Buffer.from(" ")]));
  run("sign", /does not match production template/);
  writeFileSync(path, good);
  run("sign");
  writeFileSync(path, Buffer.concat([good, Buffer.from(" ")]));
  run("push", /does not verify/);
  assert.equal(latest(cwd), undefined);

  writeFileSync(path, good);
  run("push");
  const first = latest(cwd)!;
  verifyBundle(readTree(cwd, first), pub);
  const firstSite = site();
  const initial = addToSite(cwd, firstSite, pinned)!;
  assert.equal(initial.source, first);
  assert.throws(() => addToSite(cwd, firstSite, pinned), /already contains/);
  assert.throws(() => addToSite(cwd, site(), join(keys, "a.pub")), {
    code: "signature.untrusted_key",
    path: "arg.signature",
    fields: { key_id: "0549996BF0E723C0" },
  });
  rmSync(join(dir, SIGNATURE));
  run("sign");
  run("push");
  assert.equal(latest(cwd), first);
  // A fresh build after a failed deployment must repopulate the site even
  // though this signing run created no commit.
  assert.deepEqual(addToSite(cwd, site(), pinned), initial);
  rmSync(join(dir, SIGNATURE));
  candidate(dir, ("sha512:" + "bc".repeat(64)) as ResourceChecksum);
  run("sign");
  run("push");
  const second = latest(cwd)!;
  assert.notEqual(second, first);
  assert.equal(git("rev-parse", second + "^"), first);
  verifyBundle(readTree(cwd, second), pub);
  const nextSite = site();
  const next = addToSite(cwd, nextSite, pinned)!;
  assert.equal(next.source, second);
  let serving = firstSite;
  const server = createServer((request, response) => {
    const name = request.url?.split("/").at(-1);
    if (
      !name ||
      ![MANIFEST, SIGNATURE, SUMMARY, SNAPSHOT].some((file) => file === name)
    ) {
      response.writeHead(404).end();
      return;
    }
    response.end(readFileSync(join(serving, name)));
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  const url = new URL(
    "http://127.0.0.1:" + address.port + "/resources-manifest/",
  );
  await assert.rejects(
    probeSite(url, next.hashes, pub),
    /differs from manifest branch/,
  );
  serving = nextSite;
  assert.equal(await probeSite(url, next.hashes, pub), next.manifest);
  copyFileSync(join(firstSite, SIGNATURE), join(nextSite, SIGNATURE));
  await assert.rejects(probeSite(url, next.hashes, pub), {
    code: "signature.verification_failed",
    path: "arg.signature",
    fields: { key_id: "0549996BF0E723C0" },
  });
});
