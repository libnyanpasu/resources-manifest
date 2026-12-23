// The generator's configuration file (design §9.10): the authored template and
// the options of a run. Secrets never appear here; the config names the
// environment variables that hold them.
import type { ResourceManifestTemplate } from "@manifest/metadata";
import type { SignatureAlgorithm } from "@manifest/runtime";

export interface GeneratorConfig {
  /** The authored template, compiled with the captured releases. */
  template: ResourceManifestTemplate;
  /** Output directory, relative to the config file; `--out` overrides it. */
  out?: string;
  github?: GithubConfig;
  /** Signs `resources.json` when present (design §9.1). */
  signing?: SigningConfig;
}

export interface GithubConfig {
  /** REST API base URL. Defaults to `https://api.github.com`. */
  api?: string;
  /** Environment variable holding the API token. Defaults to `GITHUB_TOKEN`. */
  tokenEnv?: string;
}

export interface SigningConfig {
  algorithm: SignatureAlgorithm;
  /** The public key hosts trust; every new signature must verify with it. */
  publicKey: string;
  /** Environment variable holding the secret key, such as a minisign `.key` file. */
  secretKeyEnv: string;
  /** Environment variable holding the passphrase of an encrypted secret key. */
  passphraseEnv?: string;
}

/** Types a config file's default export. */
export function defineConfig(config: GeneratorConfig): GeneratorConfig {
  return config;
}
