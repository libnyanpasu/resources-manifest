import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { latest, readDirectory, readTree, stage, SIGNATURE } from "./branch.ts";
import { probeSite } from "./site.ts";
import { signCandidate, verifyBundle, sameRelease } from "./verify.ts";

function push(directory: string, publicKey: string) {
  const token = process.env.MANIFEST_PUSH_TOKEN;
  delete process.env.MANIFEST_PUSH_TOKEN;
  const cwd = process.cwd();
  const files = readDirectory(directory, true);
  const current = verifyBundle(files, publicKey);
  const parent = latest(cwd);
  if (parent) {
    const previous = readTree(cwd, parent);
    // A retired key must not prevent re-signing the same manifest with the
    // new one. Only an already verified publication can suppress a push.
    try {
      if (sameRelease(verifyBundle(previous, publicKey), current)) {
        console.log("Manifest already current at " + parent);
        return;
      }
    } catch {
      console.warn("Previous publication failed current checks, replacing it");
    }
  }

  const { tree, changed } = stage(cwd, files, parent);
  verifyBundle(readTree(cwd, tree), publicKey);
  if (!changed) return;
  const commit = spawnSync(
    "git",
    [
      "commit-tree",
      tree,
      ...(parent ? ["-p", parent] : []),
      "-m",
      "chore(manifest): publish verified resources",
    ],
    { encoding: "utf8" },
  );
  if (commit.status !== 0) throw new Error("git commit-tree failed");
  const sha = commit.stdout.trim();
  verifyBundle(readTree(cwd, sha), publicKey);
  const args = token
    ? [
        "-c",
        "credential.helper=",
        "-c",
        'credential.helper=!f() { echo username=x-access-token; echo "password=$MANIFEST_PUSH_TOKEN"; }; f',
        "push",
        "https://github.com/libnyanpasu/resources-manifest.git",
      ]
    : ["push", "origin"];
  const result = spawnSync("git", [...args, sha + ":refs/heads/manifest"], {
    env: { ...process.env, MANIFEST_PUSH_TOKEN: token },
    stdio: "inherit",
  });
  if (result.status !== 0) throw new Error("manifest push failed");
  console.log("Published " + sha);
}

if (import.meta.main) {
  const [operation, directory] = process.argv.slice(2);
  if (!directory) throw new Error("missing publication directory");
  const publicKey = readFileSync(
    new URL("../manifest.pub", import.meta.url),
    "utf8",
  );
  if (operation === "sign") {
    const key = process.env.MANIFEST_SIGNING_KEY;
    if (!key) throw new Error("missing signing key");
    const signature = signCandidate(
      readDirectory(directory, false),
      publicKey,
      key,
      process.env.MANIFEST_SIGNING_PASSPHRASE || null,
    );
    writeFileSync(join(directory, SIGNATURE), signature, { flag: "wx" });
  } else if (operation === "push") {
    push(directory, publicKey);
  } else if (operation === "probe") {
    const site = new URL(directory);
    if (site.protocol !== "https:")
      throw new Error("expected an HTTPS deployment");
    if (!site.pathname.endsWith("/")) site.pathname += "/";
    const digest = await probeSite(
      site,
      process.env.EXPECTED_HASHES ?? "",
      publicKey,
    );
    console.log(
      "Verified deployment of " +
        process.env.MANIFEST_SOURCE +
        " SHA-256 " +
        digest,
    );
  } else throw new Error("unknown publisher operation");
}
