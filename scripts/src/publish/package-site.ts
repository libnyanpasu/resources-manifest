import { execFileSync } from "node:child_process";
import { appendFileSync, mkdirSync } from "node:fs";
import { join } from "node:path";

import { root } from "../shared/repo-paths.ts";
import { addToSite } from "./site.ts";

const site = join(root, "packages/manifest-viewer/dist");
const publication = addToSite(
  root,
  site,
  join(root, "packages/manifest-generator/manifest.pub"),
);
if (publication) {
  const { source, manifest, hashes } = publication;
  console.log("Site source " + source + " SHA-256 " + manifest);
  if (process.env.GITHUB_OUTPUT)
    appendFileSync(
      process.env.GITHUB_OUTPUT,
      "source=" + source + "\nhashes=" + hashes + "\n",
    );
} else {
  console.log("No manifest branch, packaging only the viewer");
}

mkdirSync(join(root, "target"), { recursive: true });
execFileSync(
  "tar",
  ["-cf", join(root, "target/artifact.tar"), "-C", site, "."],
  { stdio: "inherit" },
);
