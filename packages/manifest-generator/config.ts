// The generator's configuration file (design §9.10): the authored template and
// the options of a run. Secrets never appear here; the config names the
// environment variables that hold them.
import type { ResourceManifestTemplate } from "@manifest/metadata";

export interface GeneratorConfig {
  /** The authored template, compiled with the captured releases. */
  template: ResourceManifestTemplate;
  /** Output directory, relative to the config file; `--out` overrides it. */
  out?: string;
  github?: GithubConfig;
}

export interface GithubConfig {
  /** REST API base URL. Defaults to `https://api.github.com`. */
  api?: string;
  /** Environment variable holding the API token. Defaults to `GITHUB_TOKEN`. */
  tokenEnv?: string;
}

/** Types a config file's default export. */
export function defineConfig(config: GeneratorConfig): GeneratorConfig {
  return config;
}
