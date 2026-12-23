import { copyFileSync, existsSync, mkdirSync, rmSync } from "node:fs";
import { join } from "node:path";

import { build } from "esbuild";

import { root } from "../shared/repo-paths.ts";

// The trusted job uploads this closed set of files. The signing runner does
// not install packages, build wasm or import a config from the candidate.
const out = join(root, "target/publisher");
await build({
  entryPoints: [join(root, "scripts/src/publish/publisher.ts")],
  platform: "node",
  format: "esm",
  bundle: true,
  target: "node24",
  outfile: join(out, "bin/publisher.mjs"),
});
mkdirSync(join(out, "wasm"), { recursive: true });
copyFileSync(
  join(root, "packages/manifest-runtime/wasm/manifest_wasm_bg.wasm"),
  join(out, "wasm/manifest_wasm_bg.wasm"),
);
const key = join(root, "packages/manifest-generator/manifest.pub");
const pinned = join(out, "manifest.pub");
if (existsSync(key)) copyFileSync(key, pinned);
else rmSync(pinned, { force: true });
