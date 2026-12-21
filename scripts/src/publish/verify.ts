import { isDeepStrictEqual } from "node:util";

import { config, summarize } from "@manifest/generator/publication";
import type {
  ChecksumAlgorithm,
  ManifestSnapshot,
  ResourceManifest,
} from "@manifest/metadata";
import {
  checkAlgorithm,
  compileManifest,
  sign,
  validateManifest,
  verifySign,
} from "@manifest/runtime";

import {
  MANIFEST,
  SIGNATURE,
  SNAPSHOT,
  SUMMARY,
  type Bundle,
} from "./branch.ts";

type Candidate = Omit<Bundle, typeof SIGNATURE>;

// The template comes from the reviewed main commit bundled with this tool.
// An artifact supplies only data. Reproduction binds the URLs, parsers,
// variants and archive paths to that template before signing.
function validateCandidate(candidate: Candidate) {
  const snapshot: ManifestSnapshot = JSON.parse(
    candidate[SNAPSHOT].toString("utf8"),
  );
  if (typeof snapshot.observed_at !== "string" || !snapshot.observed_at)
    throw new Error("missing observation time");
  for (const [id, resource] of Object.entries(config.template.resources)) {
    const prefix =
      "https://api.github.com/repos/" +
      resource.source!.owner +
      "/" +
      resource.source!.repo +
      "/releases/";
    for (const source of Object.values(snapshot.resources[id] ?? {})) {
      const releases =
        source.type === "history" ? source.releases : [source.release];
      for (const release of releases) {
        if (release.url !== prefix + release.id)
          throw new Error("unexpected release source for " + id);
      }
    }
  }
  const manifest = compileManifest(
    config.template,
    snapshot,
    snapshot.observed_at,
  );
  const expected = Buffer.from(JSON.stringify(manifest, null, 2) + "\n");
  if (!expected.equals(candidate[MANIFEST]))
    throw new Error("manifest does not match production template and snapshot");
  if (!Buffer.from(summarize(manifest)).equals(candidate[SUMMARY]))
    throw new Error("summary does not match manifest");
  checkDigests(manifest);
  return manifest;
}

function checkDigests(manifest: ResourceManifest) {
  for (const resource of Object.values(manifest.resources)) {
    for (const variant of resource.variants) {
      for (const { version } of Object.values(variant.artifacts)) {
        const releases =
          version.type === "static"
            ? version.releases
            : version.fallback
              ? [version.fallback]
              : [];
        for (const release of releases) {
          if (release.checksum) {
            const algorithm = release.checksum.split(
              ":",
            )[0] as ChecksumAlgorithm;
            checkAlgorithm(algorithm);
          } else if (
            version.type === "static" &&
            release.version === version.latest
          )
            throw new Error("missing latest checksum");
        }
      }
    }
  }
}

export function signCandidate(
  candidate: Candidate,
  publicKey: string,
  secretKey: string,
  passphrase: string | null,
) {
  validateCandidate(candidate);
  const signature = sign(
    "minisign",
    secretKey,
    passphrase,
    candidate[MANIFEST],
  );
  verifySign("minisign", [publicKey], candidate[MANIFEST], signature);

  return Buffer.from(signature);
}

export function verifyPair(
  bytes: Buffer,
  signature: Buffer,
  publicKey: string,
) {
  verifySign("minisign", [publicKey], bytes, signature.toString("utf8"));
  const manifest: ResourceManifest = JSON.parse(
    new TextDecoder("utf-8", { fatal: true }).decode(bytes),
  );
  using validated = validateManifest(manifest);
  void validated;
  checkDigests(manifest);

  return manifest;
}

export function verifyBundle(bundle: Bundle, publicKey: string) {
  verifyPair(bundle[MANIFEST], bundle[SIGNATURE], publicKey);
  return validateCandidate(bundle);
}

export function sameRelease(
  previous: ResourceManifest,
  current: ResourceManifest,
) {
  return isDeepStrictEqual(
    { ...previous, updated_at: current.updated_at },
    current,
  );
}
