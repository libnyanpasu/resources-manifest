import { execFileSync, spawnSync } from "node:child_process";
import { lstatSync, readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";

export const MANIFEST = "resources.json";
export const SIGNATURE = "resources.json.minisig";
export const SUMMARY = "summary.md";
export const SNAPSHOT = "snapshot.json";
const LIMITS = {
  [MANIFEST]: 2 * 1024 * 1024,
  [SIGNATURE]: 16 * 1024,
  [SUMMARY]: 2 * 1024 * 1024,
  [SNAPSHOT]: 16 * 1024 * 1024,
};
export type Filename = keyof typeof LIMITS;
export type Bundle = Record<Filename, Buffer>;
export const FILES = Object.keys(LIMITS) as Filename[];

function checkNames(names: string[], files: Filename[]) {
  if (
    names.length !== files.length ||
    files.some((name) => !names.includes(name))
  ) {
    throw new Error("expected exactly " + files.join(", "));
  }
}

export function checkSize(name: Filename, size: number) {
  if (!Number.isSafeInteger(size) || size <= 0 || size > LIMITS[name]) {
    throw new Error("invalid size for " + name);
  }
}

export function readDirectory(directory: string, signed: true): Bundle;
export function readDirectory(
  directory: string,
  signed: false,
): Omit<Bundle, typeof SIGNATURE>;
export function readDirectory(directory: string, signed: boolean) {
  const files = FILES.filter((name) => signed || name !== SIGNATURE);
  checkNames(readdirSync(directory), files);
  const read = (name: Filename): Buffer => {
    const path = join(directory, name);
    const stat = lstatSync(path);
    if (!stat.isFile()) throw new Error("expected regular file " + name);
    checkSize(name, stat.size);
    const bytes = readFileSync(path);
    checkSize(name, bytes.length);
    return bytes;
  };
  const candidate = {
    [MANIFEST]: read(MANIFEST),
    [SNAPSHOT]: read(SNAPSHOT),
    [SUMMARY]: read(SUMMARY),
  };

  return signed ? { ...candidate, [SIGNATURE]: read(SIGNATURE) } : candidate;
}

const REF = "refs/heads/manifest";

function git(cwd: string, args: string[], input?: Buffer | string) {
  return execFileSync("git", args, {
    cwd,
    input,
    maxBuffer: LIMITS[SNAPSHOT],
    stdio: ["pipe", "pipe", "inherit"],
  });
}

// Resolve once after acquiring the workflow lock. A network failure must
// never be treated as an empty branch.
export function latest(cwd: string): string | undefined {
  const probe = spawnSync(
    "git",
    ["ls-remote", "--exit-code", "--heads", "origin", REF],
    { cwd },
  );
  if (probe.status === 2) return undefined;
  if (probe.status !== 0) throw new Error("manifest branch lookup failed");
  git(cwd, ["fetch", "--quiet", "--no-tags", "origin", REF]);

  return git(cwd, ["rev-parse", "FETCH_HEAD"]).toString().trim();
}

// Read raw blobs without checkout filters or platform line-ending conversions.
export function readTree(cwd: string, tree: string): Bundle {
  const entries = git(cwd, ["ls-tree", "-zl", tree]).toString().split("\0");
  entries.pop();
  const blobs = entries.map((line) => {
    const match = /^100644 blob ([0-9a-f]+) +([0-9]+)\t([^\t\n]+)$/.exec(line);
    if (!match) throw new Error("expected regular non-executable Git blob");
    return { id: match[1]!, size: Number(match[2]), name: match[3]! };
  });
  checkNames(
    blobs.map((blob) => blob.name),
    FILES,
  );
  const result = {} as Bundle;
  for (const name of FILES) {
    const blob = blobs.find((blob) => blob.name === name)!;
    checkSize(name, blob.size);
    result[name] = git(cwd, ["cat-file", "blob", blob.id]);
  }

  return result;
}

export function diffChanged(status: number | null): boolean {
  if (status === 0) return false;
  if (status === 1) return true;
  throw new Error("git diff failed with status " + status);
}

// Stage an exact tree independently of the runner's working tree and index.
export function stage(cwd: string, files: Bundle, parent: string | undefined) {
  checkNames(Object.keys(files), FILES);
  const entries = FILES.map((name) => {
    checkSize(name, files[name].length);
    const id = git(cwd, ["hash-object", "-w", "--stdin"], files[name])
      .toString()
      .trim();
    return "100644 blob " + id + "\t" + name + "\n";
  });
  const tree = git(cwd, ["mktree"], entries.join("")).toString().trim();
  const changed =
    !parent ||
    diffChanged(
      spawnSync("git", ["diff", "--quiet", parent, tree], { cwd }).status,
    );

  return { tree, changed };
}
