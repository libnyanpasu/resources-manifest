# @manifest/generator

Generates the v2 resource manifest described by a config file: by default the
cores clash-nyanpasu ships (Mihomo, Meow and Clash Rust) and its geodata.
Compilation runs in the wasm core through `@manifest/runtime`; run
`pnpm run build:wasm` first.

```sh
GITHUB_TOKEN=... pnpm --filter @manifest/generator run start --out ./manifest
```

The package command is `manifest-generate [-c, --config <path>] [-o, --out <dir>]`
(`--help` lists the options). `--config` defaults to `manifest.config.ts` in the
current directory. The output directory receives `resources.json`,
`snapshot.json` and `summary.md`; `--out` overrides the config's `out`, and one
of them is required. The token is optional; it raises the GitHub REST API rate
limit and is sent only to `https://api.github.com`. GitHub IDs are read from the
response text, so the snapshot keeps every digit.

## Config

A config file default-exports `defineConfig({ ... })` from
`@manifest/generator/config` and is imported directly through Node's type
stripping, so `pnpm run typecheck` checks it (design §9.10):

- `template`: the authored template, decoded strictly by the compiler;
- `out`: the output directory, relative to the config file;
- `github.api`: the REST API base URL, `https://api.github.com` by default;
- `github.tokenEnv`: the environment variable holding the token,
  `GITHUB_TOKEN` by default;
- `signing`: signs `resources.json` (design §9.1) with `algorithm`
  (`"minisign"`), the `publicKey` hosts trust, and the environment variables
  `secretKeyEnv`, holding the contents of the `.key` file, and
  `passphraseEnv`, for an encrypted key.

Secrets never appear in the config; it names the environment variables that
hold them. A field of the wrong type fails with `config.invalid` before any
request is made, naming the field, and an empty secret variable fails with
`config.missing_env`.

The default config generates unsigned candidates. Automated signing runs in
a separate protected environment with a pinned public key. See the
[release guide](../../scripts/README.md#publication-and-key-rotation). Keep the
production private key out of the generator.

## What it produces

The default config [`manifest.config.ts`](manifest.config.ts) holds the
authored template (design §9.4, §9.9). Each core resource (category `core`) has
a `stable` variant with the newest eight releases as static history and an
`alpha` variant resolved remotely; both hold, for every platform, the build
that runs on clash-nyanpasu's minimum systems and are the platform defaults.
Upstream builds that need more or link differently, such as Mihomo's x86-64-v3
or Clash Rust's glibc, musl and static-CRT builds, are optional variants beside
them, tagged with `cpu`, `libc` or `crt` on top of the channel tag and covering
only the platforms where they differ. Each geodata resource (category
`geodata`) has one `latest` variant whose artifact covers every platform,
resolved remotely from the rolling release of MetaCubeX/meta-rules-dat. The
template declares where releases come from; it carries no history, fallback or
checksum.

A run:

1. captures every release source from the GitHub repository named by the
   resource's `source.owner` and `source.repo`: the newest non-draft,
   non-prerelease releases for a history source, the tagged release for a tag
   source, each with all its assets and digests;
2. compiles a provisional manifest and resolves every alpha artifact's version
   through its own remote version plan, exactly as a host does with
   `finishVersion`;
3. reads each tag release again and compiles the final manifest with the
   observed versions as fallbacks.

`resources.json` is the compiled manifest and `snapshot.json` the captured
releases it was compiled from; compiling the template with that snapshot and
the manifest's `updated_at` reproduces the manifest byte for byte. When
signing, `resources.json.minisig` is the detached signature over the bytes of
`resources.json`; hosts verify it before decoding the manifest.
[`summary.md`](summary.ts) is a review aid rendered from the manifest alone: one
table per resource, with a row per variant and platform giving the artifact,
version, version source, checksum source and checksum kind. Consumers do not
read it.

No file is written when the new manifest equals the existing `resources.json`
apart from `updated_at`, the existing `snapshot.json` still reproduces it, the
existing `summary.md` matches it, and the existing signature verifies the
existing manifest with the public key, or, without signing, there is none.
Each file is replaced through a temporary file and a rename: the snapshot, then
the manifest, then its signature, then the summary. Unsigned runs refuse to
overwrite signed output. A missing or malformed existing file, a snapshot that no
longer reproduces the manifest, a stale summary or a signature that does not
verify makes the next run rewrite them all.

The generator does not write the v1 `version.json`; clash-nyanpasu's upstream
scripts keep producing it until they are retired.

## Failures

The run fails and writes nothing when:

- the signing key cannot be read, for example with a wrong passphrase, or does
  not pair with `signing.publicKey`; this is checked before any request, and
  every new signature is verified with the public key before it is written;

- the artifacts of one tag source report different versions, or the tag
  release changes between the two reads, which means upstream is publishing;
  the next scheduled run retries;
- compilation fails, for example because the newest release lacks an
  artifact; every underlying `compile.*`, `validate.*` or render error is
  printed with its code and path;
- the latest release of a stable artifact has no SHA-256 or SHA-512 digest, which would leave the
  default selection with checksum kind `none`;
- a request fails or exceeds its limit. All requests live in
  [`http.ts`](http.ts), with a 30-second timeout covering the body, a 2 MiB limit
  for version responses and 16 MiB for GitHub API pages.

Errors are printed as `error: <code>: <message>` with a nonzero exit status.
