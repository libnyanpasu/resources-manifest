import { createHash } from "node:crypto";
import { existsSync, lstatSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import {
  FILES,
  MANIFEST,
  latest,
  readTree,
  checkSize,
  type Bundle,
  type Filename,
} from "./branch.ts";
import { verifyBundle } from "./verify.ts";

function digest(bytes: Buffer) {
  return createHash("sha256").update(bytes).digest("hex");
}

function fingerprints(files: Bundle) {
  return FILES.map((name) => digest(files[name])).join(",");
}

// The workflow lock spans source selection, build, deployment and the probe.
// A missing branch is the sole viewer-only case.
export function addToSite(cwd: string, site: string, publicKeyFile: string) {
  for (const name of FILES) {
    if (existsSync(join(site, name)))
      throw new Error("site already contains " + name);
  }
  const source = latest(cwd);
  if (!source) return;
  const publicKey = readFileSync(publicKeyFile, "utf8");
  const files = readTree(cwd, source);
  verifyBundle(files, publicKey);

  for (const name of FILES) {
    const path = join(site, name);
    writeFileSync(path, files[name], { flag: "wx", mode: 0o644 });
    const stat = lstatSync(path);
    if (
      !stat.isFile() ||
      stat.mode & 0o111 ||
      !readFileSync(path).equals(files[name])
    )
      throw new Error("site copy differs for " + name);
  }
  return {
    source,
    manifest: digest(files[MANIFEST]),
    hashes: fingerprints(files),
  };
}

async function fetchFile(site: URL, name: Filename) {
  const response = await fetch(new URL(name, site), {
    redirect: "error",
    cache: "no-store",
    signal: AbortSignal.timeout(30000),
  });
  if (!response.ok || !response.body) throw new Error("cannot fetch " + name);
  const chunks: Uint8Array[] = [];
  let size = 0;
  for await (const chunk of response.body) {
    size += chunk.length;
    checkSize(name, size);
    chunks.push(chunk);
  }
  checkSize(name, size);

  return Buffer.concat(chunks, size);
}

export async function probeSite(
  site: URL,
  expected: string,
  publicKey: string,
) {
  const files = {} as Bundle;
  for (const name of FILES) files[name] = await fetchFile(site, name);
  verifyBundle(files, publicKey);
  if (fingerprints(files) !== expected)
    throw new Error("site differs from manifest branch");

  return digest(files[MANIFEST]);
}
