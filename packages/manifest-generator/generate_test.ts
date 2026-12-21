import assert from "node:assert/strict";
import {
  mkdtemp,
  readFile,
  readdir,
  rm,
  stat,
  writeFile,
} from "node:fs/promises";
import { createServer } from "node:http";
import { join } from "node:path";
import { test, type TestContext } from "node:test";
import { fileURLToPath } from "node:url";
import type {
  ManifestSnapshot,
  ResourceManifest,
  ResourceManifestTemplate,
  SupportedPlatform,
} from "@manifest/metadata";
import {
  ManifestRuntimeError,
  compileManifest,
  finishVersion,
  planDownload,
  planVersion,
  selectVariant,
  validateManifest,
  verifySign,
} from "@manifest/runtime";
import { getJson } from "./http.ts";
import { generate, run, type ManifestSigning } from "./main.ts";
import { summarize } from "./summary.ts";
import config from "./manifest.config.ts";

const NOW = new Date("2026-11-09T12:00:00Z");
const digest = (byte: string) => `sha256:${byte.repeat(32)}`;

interface Release {
  id: number;
  /** Decimal ID emitted instead of `id`, for IDs beyond 2^53. */
  apiId?: string;
  tag_name: string;
  draft?: boolean;
  prerelease?: boolean;
  assets: { id: number; name: string; digest?: string }[];
}

/** A local stand-in for the GitHub REST API and release downloads. */
async function upstream(t: TestContext) {
  const releases: Release[] = [];
  const alpha: Release = {
    id: 900,
    tag_name: "alpha",
    prerelease: true,
    assets: [
      { id: 901, name: "pkg-alpha-1-linux.gz", digest: digest("a1") },
      { id: 902, name: "pkg-alpha-1-win.zip", digest: digest("a2") },
    ],
  };
  const versions: Record<string, string> = {
    "linux-amd64": "alpha-1\n",
    "windows-x86_64": "alpha-1\n",
  };
  const requests: string[] = [];
  const authorizations: (string | undefined)[] = [];
  let alphaReads = 0;
  const state = {
    releases,
    alpha,
    versions,
    requests,
    authorizations,
    /** Called before the n-th (1-based) read of the alpha release. */
    onAlphaRead: (_read: number) => {},
  };

  // IDs are written as raw number tokens, so they can exceed 2^53.
  const rawId = (release: Release) => release.apiId ?? String(release.id);
  const toApi = (release: Release) => ({
    id: `#ID:${rawId(release)}`,
    tag_name: release.tag_name,
    url: `${base}/api/repos/o/r/releases/${rawId(release)}`,
    draft: release.draft ?? false,
    prerelease: release.prerelease ?? false,
    published_at: `2026-11-0${(release.id % 9) + 1}T00:00:00Z`,
  });
  const page = <T>(items: T[], url: URL) => {
    const size = Number(url.searchParams.get("per_page"));
    const index = Number(url.searchParams.get("page"));
    return items.slice((index - 1) * size, index * size);
  };

  const server = createServer((request, response) => {
    const url = new URL(request.url!, base);
    requests.push(url.pathname + url.search);
    authorizations.push(request.headers.authorization);
    const json = (value: unknown) => {
      response.writeHead(200, { "Content-Type": "application/json" });
      response.end(JSON.stringify(value).replace(/"#ID:(\d+)"/g, "$1"));
    };
    if (url.pathname === "/api/repos/o/r/releases") {
      return json(page(releases.map(toApi), url));
    }
    if (url.pathname === "/api/repos/o/r/releases/tags/alpha") {
      state.onAlphaRead(++alphaReads);
      return json(toApi(alpha));
    }
    const assets = /^\/api\/repos\/o\/r\/releases\/(\d+)\/assets$/.exec(
      url.pathname,
    );
    if (assets) {
      const release = [alpha, ...releases].find(
        (item) => rawId(item) === assets[1],
      );
      return json(
        page(
          release!.assets.map((asset) => ({
            ...asset,
            id: `#ID:${asset.id}`,
            digest: asset.digest ?? null,
            updated_at: `2026-11-09T0${asset.id % 10}:00:00Z`,
          })),
          url,
        ),
      );
    }
    const version = /^\/o\/r\/download\/alpha\/version-(.+)\.txt$/.exec(
      url.pathname,
    );
    if (version && versions[version[1]!]) {
      response.writeHead(200);
      return response.end(versions[version[1]!]);
    }
    response.writeHead(404);
    response.end();
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(
    () =>
      new Promise<void>((resolve, reject) => {
        server.close((error) => (error ? reject(error) : resolve()));
        server.closeAllConnections();
      }),
  );
  const address = server.address();
  assert.ok(address && typeof address === "object");
  const base = `http://127.0.0.1:${address.port}`;
  return { ...state, base, state };
}

function template(base: string, limit = 2): ResourceManifestTemplate {
  const artifacts = {
    "linux-amd64": "pkg-{version}-linux.gz",
    "windows-x86_64": "pkg-{version}-win.zip",
  };
  return {
    manifest_version: "2.0",
    registries: {
      release: {
        name: "Releases",
        url_template: `${base}/{owner}/{repo}/download/{release}/{artifact}`,
      },
    },
    resources: {
      sample: {
        name: "Sample",
        category: "core",
        registry: "release",
        source: { owner: "o", repo: "r" },
        tags: {
          "channel:stable": { name: "Stable", group: "channel" },
          "channel:alpha": { name: "Alpha", group: "channel" },
        },
        default_variants: {
          "linux-amd64": "stable",
          "windows-x86_64": "stable",
        },
        releases: {
          stable: { type: "history", limit },
          alpha: { type: "tag", tag: "alpha" },
        },
        variants: [
          {
            id: "stable",
            name: "Stable",
            tags: ["channel:stable"],
            source: { release: "{version}" },
            artifacts: Object.fromEntries(
              Object.entries(artifacts).map(([platform, artifact]) => [
                platform,
                { artifact, version: { type: "static", releases: "stable" } },
              ]),
            ),
          },
          {
            id: "alpha",
            name: "Alpha",
            tags: ["channel:alpha"],
            source: { release: "alpha" },
            artifacts: Object.fromEntries(
              Object.entries(artifacts).map(([platform, artifact]) => [
                platform,
                {
                  artifact,
                  version: {
                    type: "remote",
                    releases: "alpha",
                    latest: {
                      resource: {
                        registry: "release",
                        artifact: "version-{platform}.txt",
                      },
                      parser: { type: "text" },
                    },
                  },
                },
              ]),
            ),
          },
        ],
      },
    },
  };
}

/** 100 prereleases and drafts on the first page force a second page. */
function seed(releases: Release[]): void {
  for (let id = 1; id <= 100; id++) {
    releases.push({
      id: 1000 + id,
      tag_name: `pre-${id}`,
      prerelease: id % 2 === 0,
      draft: id % 2 === 1,
      assets: [],
    });
  }
  const many = Array.from({ length: 120 }, (_, index) => ({
    id: 3000 + index,
    name: `extra-${String(index).padStart(3, "0")}.txt`,
  }));
  releases.push(
    {
      id: 30,
      tag_name: "v3",
      assets: [
        { id: 301, name: "pkg-v3-linux.gz", digest: digest("31") },
        {
          id: 302,
          name: "pkg-v3-win.zip",
          digest: "SHA256:" + "3B".repeat(32),
        },
        ...many,
      ],
    },
    {
      id: 20,
      tag_name: "v2",
      assets: [{ id: 201, name: "pkg-v2-linux.gz", digest: digest("21") }],
    },
    {
      id: 10,
      tag_name: "v1",
      assets: [{ id: 101, name: "pkg-v1-linux.gz", digest: digest("11") }],
    },
  );
}

async function output(t: TestContext): Promise<string> {
  const directory = await mkdtemp(
    fileURLToPath(new URL(".generate-test-", import.meta.url)),
  );
  t.after(() => rm(directory, { recursive: true, force: true }));
  return directory;
}

async function written(directory: string) {
  return {
    manifest: JSON.parse(
      await readFile(join(directory, "resources.json"), "utf8"),
    ) as ResourceManifest,
    snapshot: JSON.parse(
      await readFile(join(directory, "snapshot.json"), "utf8"),
    ) as ManifestSnapshot,
  };
}

test("captures paginated history and observes alpha versions", async (t) => {
  const server = await upstream(t);
  seed(server.releases);
  const out = await output(t);
  const logs: string[] = [];

  assert.equal(
    await generate({
      out,
      template: template(server.base),
      api: `${server.base}/api`,
      now: NOW,
      log: (line) => logs.push(line),
    }),
    true,
  );
  const { manifest, snapshot } = await written(out);

  const history = snapshot.resources.sample!.stable!;
  assert.equal(history.type, "history");
  if (history.type !== "history") assert.fail();
  assert.deepEqual(
    history.releases.map((release) => release.tag),
    ["v3", "v2"],
  );
  assert.equal(history.releases[0]!.assets.length, 122);
  assert.equal(history.releases[0]!.id, "30");
  assert.equal(snapshot.observed_at, NOW.toISOString());

  const [stable, alpha] = manifest.resources.sample!.variants;
  assert.deepEqual(stable!.artifacts["windows-x86_64"]!.version, {
    type: "static",
    latest: "v3",
    releases: [
      {
        version: "v3",
        checksum: digest("3b"),
        published_at: "2026-11-04T00:00:00Z",
      },
    ],
  });
  assert.deepEqual(
    stable!.artifacts["linux-amd64"]!.version.type === "static" &&
      stable!.artifacts["linux-amd64"]!.version.releases.map(
        (release) => release.version,
      ),
    ["v3", "v2"],
  );
  const remote = alpha!.artifacts["linux-amd64"]!.version;
  assert.equal(remote.type, "remote");
  if (remote.type !== "remote") assert.fail();
  assert.deepEqual(remote.fallback, {
    version: "alpha-1",
    checksum: digest("a1"),
    published_at: "2026-11-09T01:00:00Z",
  });
  assert.equal(manifest.updated_at, NOW.toISOString());
  assert.ok(logs.includes("observe sample.alpha = alpha-1"), logs.join("\n"));
  // The first page held only drafts and prereleases.
  assert.ok(
    server.requests.includes("/api/repos/o/r/releases?per_page=100&page=2"),
  );
});

test("identical inputs produce identical files and an unchanged run writes nothing", async (t) => {
  const server = await upstream(t);
  seed(server.releases);
  const first = await output(t);
  const second = await output(t);
  const options = {
    template: template(server.base),
    api: `${server.base}/api`,
    now: NOW,
  };

  await generate({ ...options, out: first });
  await generate({ ...options, out: second });
  for (const file of ["resources.json", "snapshot.json", "summary.md"]) {
    assert.equal(
      await readFile(join(first, file), "utf8"),
      await readFile(join(second, file), "utf8"),
      file,
    );
  }

  const before = await readFile(join(first, "resources.json"), "utf8");
  assert.equal(
    await generate({
      ...options,
      out: first,
      now: new Date("2026-11-10T00:00:00Z"),
    }),
    false,
  );
  assert.equal(await readFile(join(first, "resources.json"), "utf8"), before);
});

test("artifacts of one source reporting different versions fail without writing", async (t) => {
  const server = await upstream(t);
  seed(server.releases);
  server.versions["windows-x86_64"] = "alpha-2\n";
  const out = await output(t);

  await assert.rejects(
    generate({
      out,
      template: template(server.base),
      api: `${server.base}/api`,
      now: NOW,
    }),
    /sample\.alpha: artifacts report versions alpha-1 and alpha-2/,
  );
  assert.deepEqual(await readdir(out), []);
});

test("a tag release changing while its version is observed fails without writing", async (t) => {
  const server = await upstream(t);
  seed(server.releases);
  server.state.onAlphaRead = (read) => {
    if (read === 2) server.alpha.assets[0]!.digest = digest("b1");
  };
  const out = await output(t);

  await assert.rejects(
    generate({
      out,
      template: template(server.base),
      api: `${server.base}/api`,
      now: NOW,
    }),
    /sample\.alpha: release alpha changed while observing its version/,
  );
  assert.deepEqual(await readdir(out), []);
});

test("an alpha artifact for any platform is observed on every platform", async (t) => {
  const server = await upstream(t);
  seed(server.releases);
  const out = await output(t);
  const authored = template(server.base);
  const alpha = authored.resources.sample!.variants[1]!;
  alpha.artifacts = {
    any: {
      artifact: "pkg-{version}-linux.gz",
      version: {
        type: "remote",
        releases: "alpha",
        latest: {
          resource: {
            registry: "release",
            artifact: "version-linux-amd64.txt",
          },
          parser: { type: "text" },
        },
      },
    },
  };

  await generate({
    out,
    template: authored,
    api: `${server.base}/api`,
    now: NOW,
  });
  const { manifest } = await written(out);

  const artifacts = manifest.resources.sample!.variants[1]!.artifacts;
  assert.equal(Object.keys(artifacts).length, 6);
  for (const artifact of Object.values(artifacts)) {
    assert.equal(artifact.artifact, "pkg-{version}-linux.gz");
    assert.deepEqual(
      artifact.version.type === "remote" && artifact.version.fallback,
      {
        version: "alpha-1",
        checksum: digest("a1"),
        published_at: "2026-11-09T01:00:00Z",
      },
    );
  }
});

/** Writes a config file exporting `body` through `defineConfig`. */
async function writeConfig(
  directory: string,
  name: string,
  body: string,
): Promise<string> {
  const file = join(directory, name);
  await writeFile(
    file,
    `import { defineConfig } from "@manifest/generator/config";
export default defineConfig(${body});
`,
  );
  return file;
}

test("the command line loads a config and writes to its out directory", async (t) => {
  const server = await upstream(t);
  seed(server.releases);
  const directory = await output(t);
  const file = await writeConfig(
    directory,
    "manifest.config.ts",
    JSON.stringify({
      template: template(server.base),
      out: "manifest",
      github: { api: `${server.base}/api` },
    }),
  );

  assert.equal(await run(["--config", file], {}, () => {}), true);
  const { manifest } = await written(join(directory, "manifest"));
  assert.deepEqual(Object.keys(manifest.resources), ["sample"]);

  // --out overrides the config's directory.
  const other = await output(t);
  assert.equal(await run(["-c", file, "-o", other], {}, () => {}), true);
  assert.deepEqual((await readdir(other)).sort(), [
    "resources.json",
    "snapshot.json",
    "summary.md",
  ]);
});

test("invalid configs and arguments fail with their code and path", async (t) => {
  const directory = await output(t);
  const template = JSON.stringify({ manifest_version: "2.0" });
  const fails = async (
    argv: string[],
    code: string,
    path: string,
  ): Promise<void> => {
    await assert.rejects(
      run(argv, {}, () => {}),
      (error: unknown) =>
        error instanceof ManifestRuntimeError &&
        error.code === code &&
        error.path === path,
    );
  };

  const cases: [string, string][] = [
    ["42", "config"],
    ["{}", "config.template"],
    [`{ template: ${template}, out: 1 }`, "config.out"],
    [`{ template: ${template}, github: [] }`, "config.github"],
    [`{ template: ${template}, github: { api: 1 } }`, "config.github.api"],
    [
      `{ template: ${template}, github: { tokenEnv: 3 } }`,
      "config.github.tokenEnv",
    ],
  ];
  for (const [index, [body, path]] of cases.entries()) {
    const file = await writeConfig(directory, `invalid-${index}.ts`, body);
    await fails(["-c", file, "-o", directory], "config.invalid", path);
  }

  const noOut = await writeConfig(
    directory,
    "no-out.ts",
    `{ template: ${template} }`,
  );
  await fails(["-c", noOut], "cli.invalid_args", "arg.argv");
  await fails(["-c", noOut, "--bogus"], "cli.invalid_args", "arg.argv");
  await fails(["-c"], "cli.invalid_args", "arg.argv");
});

/** Conformance key A, encrypted, and B, unencrypted (conformance/README.md). */
const keys = fileURLToPath(
  new URL("../../conformance/fixtures/signature/", import.meta.url),
);
const PASSPHRASE = "correct horse battery staple";
async function signingKey(
  secret: "a" | "b",
  trusted: "a" | "b" = secret,
): Promise<ManifestSigning> {
  return {
    algorithm: "minisign",
    publicKey: await readFile(join(keys, `${trusted}.pub`), "utf8"),
    secretKey: await readFile(join(keys, `${secret}.key`), "utf8"),
    passphrase: secret === "a" ? PASSPHRASE : null,
  };
}

async function signatureVerifies(out: string): Promise<void> {
  verifySign(
    "minisign",
    [await readFile(join(keys, "a.pub"), "utf8")],
    await readFile(join(out, "resources.json")),
    await readFile(join(out, "resources.json.minisig"), "utf8"),
  );
}

test("a signed run writes a signature that verifies with the public key", async (t) => {
  const server = await upstream(t);
  seed(server.releases);
  const out = await output(t);
  const options = {
    out,
    template: template(server.base),
    api: `${server.base}/api`,
    now: NOW,
    signing: await signingKey("a"),
  };

  assert.equal(await generate(options), true);
  await signatureVerifies(out);
  assert.equal(await generate(options), false);
});

test("a secret key not paired with the public key fails before any request", async (t) => {
  const server = await upstream(t);
  const out = await output(t);

  await assert.rejects(
    generate({
      out,
      template: template(server.base),
      api: `${server.base}/api`,
      now: NOW,
      signing: await signingKey("b", "a"),
    }),
    (error: unknown) =>
      error instanceof ManifestRuntimeError &&
      error.code === "signature.untrusted_key",
  );
  assert.deepEqual(server.requests, []);
  assert.deepEqual(await readdir(out), []);
});

test("missing or stale signatures are rewritten; unsigned runs preserve signed output", async (t) => {
  const server = await upstream(t);
  seed(server.releases);
  const out = await output(t);
  const unsigned = {
    out,
    template: template(server.base),
    api: `${server.base}/api`,
    now: NOW,
  };
  const signed = { ...unsigned, signing: await signingKey("a") };
  const signature = join(out, "resources.json.minisig");

  await generate(signed);
  await rm(signature);
  assert.equal(await generate(signed), true);
  await signatureVerifies(out);

  // A signature by another key does not verify with the public key.
  const other = await readFile(join(keys, "message.json.b.minisig"), "utf8");
  await writeFile(signature, other);
  assert.equal(await generate(signed), true);
  await signatureVerifies(out);

  await assert.rejects(generate(unsigned), /refusing to overwrite/);
  await signatureVerifies(out);
});

test("the command line signs with secrets from the named variables", async (t) => {
  const server = await upstream(t);
  seed(server.releases);
  const directory = await output(t);
  const publicKey = await readFile(join(keys, "a.pub"), "utf8");
  const config = (signing: object) =>
    JSON.stringify({
      template: template(server.base),
      out: "manifest",
      github: { api: `${server.base}/api` },
      signing,
    });
  const signing = {
    algorithm: "minisign",
    publicKey,
    secretKeyEnv: "MANIFEST_KEY",
    passphraseEnv: "MANIFEST_PASSPHRASE",
  };
  const file = await writeConfig(directory, "signed.ts", config(signing));
  const env = {
    MANIFEST_KEY: await readFile(join(keys, "a.key"), "utf8"),
    MANIFEST_PASSPHRASE: PASSPHRASE,
  };

  assert.equal(await run(["-c", file], env, () => {}), true);
  await signatureVerifies(join(directory, "manifest"));

  const fails = async (
    argv: string[],
    environment: Record<string, string>,
    code: string,
    path: string,
  ) =>
    assert.rejects(
      run(argv, environment, () => {}),
      (error: unknown) =>
        error instanceof ManifestRuntimeError &&
        error.code === code &&
        error.path === path,
    );
  await fails(
    ["-c", file],
    { MANIFEST_KEY: env.MANIFEST_KEY },
    "config.missing_env",
    "env.MANIFEST_PASSPHRASE",
  );
  await fails(["-c", file], {}, "config.missing_env", "env.MANIFEST_KEY");
  const invalid = await writeConfig(
    directory,
    "invalid-signing.ts",
    config({ ...signing, publicKey: 1 }),
  );
  await fails(
    ["-c", invalid],
    env,
    "config.invalid",
    "config.signing.publicKey",
  );
});

test("unchanged runs keep every file; incomplete output is rewritten", async (t) => {
  const server = await upstream(t);
  seed(server.releases);
  const out = await output(t);
  const options = {
    out,
    template: template(server.base),
    api: `${server.base}/api`,
    now: NOW,
  };
  await generate(options);
  const files = ["resources.json", "snapshot.json", "summary.md"];
  const before = await Promise.all(
    files.map(async (file) => (await stat(join(out, file))).mtimeMs),
  );

  assert.equal(
    await generate({ ...options, now: new Date("2026-11-10T00:00:00Z") }),
    false,
  );
  assert.deepEqual(
    await Promise.all(
      files.map(async (file) => (await stat(join(out, file))).mtimeMs),
    ),
    before,
  );

  // A run interrupted after the manifest left no snapshot or summary behind.
  for (const file of ["snapshot.json", "summary.md"]) {
    await rm(join(out, file));
    assert.equal(await generate(options), true, file);
    assert.deepEqual((await readdir(out)).sort(), files);
  }

  // Earlier non-atomic writers could leave any file truncated.
  for (const file of files) {
    const text = await readFile(join(out, file), "utf8");
    await writeFile(join(out, file), text.slice(0, text.length / 2));
    assert.equal(await generate(options), true, file);
    assert.equal(await readFile(join(out, file), "utf8"), text, file);
  }

  // A valid snapshot that no longer reproduces the manifest is replaced too.
  const snapshotPath = join(out, "snapshot.json");
  const snapshot = JSON.parse(
    await readFile(snapshotPath, "utf8"),
  ) as ManifestSnapshot;
  const history = snapshot.resources.sample!.stable!;
  assert.equal(history.type, "history");
  if (history.type !== "history") assert.fail();
  history.releases[0]!.assets.find(
    (asset) => asset.name === "pkg-v3-linux.gz",
  )!.digest = `sha256:${"ff".repeat(32)}`;
  await writeFile(snapshotPath, JSON.stringify(snapshot));
  assert.equal(await generate(options), true);
  const { manifest, snapshot: repaired } = await written(out);
  assert.deepEqual(
    compileManifest(options.template, repaired, manifest.updated_at!),
    manifest,
  );
});

test("the token is sent only to the HTTPS GitHub API origin", async (t) => {
  const seen = new Map<string, string | null>();
  t.mock.method(globalThis, "fetch", async (url: string, init: RequestInit) => {
    seen.set(url, new Headers(init.headers).get("authorization"));
    return new Response("[]");
  });
  const urls = [
    "https://api.github.com/repos/o/r/releases",
    "http://api.github.com/repos/o/r/releases",
    "https://api.github.com:8443/repos/o/r/releases",
    "https://github.com/repos/o/r/releases",
  ];
  for (const url of urls) await getJson(url, { token: "secret" });
  assert.deepEqual(Object.fromEntries(seen), {
    [urls[0]!]: "Bearer secret",
    [urls[1]!]: null,
    [urls[2]!]: null,
    [urls[3]!]: null,
  });
});

test("GitHub IDs keep every digit and the token stays off other origins", async (t) => {
  const server = await upstream(t);
  seed(server.releases);
  server.releases.find((release) => release.tag_name === "v3")!.apiId =
    "9007199254740993";
  const out = await output(t);

  await generate({
    out,
    template: template(server.base),
    api: `${server.base}/api`,
    now: NOW,
    token: "secret",
  });
  const { snapshot } = await written(out);
  const history = snapshot.resources.sample!.stable!;
  assert.equal(history.type, "history");
  if (history.type !== "history") assert.fail();
  assert.equal(history.releases[0]!.id, "9007199254740993");
  assert.ok(
    server.requests.includes(
      "/api/repos/o/r/releases/9007199254740993/assets?per_page=100&page=1",
    ),
  );
  assert.deepEqual(new Set(server.authorizations), new Set([undefined]));
});

test("oversized manifests fail before replacing any output", async (t) => {
  const server = await upstream(t);
  seed(server.releases);
  const out = await output(t);
  const source = template(server.base);
  source.resources.sample!.name = "x".repeat(2 * 1024 * 1024);
  await assert.rejects(
    generate({ out, template: source, api: server.base + "/api", now: NOW }),
    /manifest exceeds 2 MiB/,
  );
  assert.deepEqual(await readdir(out), []);
});

test("weak latest checksums block generation and weak history stays display-only", async (t) => {
  const server = await upstream(t);
  seed(server.releases);
  const out = await output(t);
  const options = {
    out,
    template: template(server.base),
    api: server.base + "/api",
    now: NOW,
  };
  const latest = server.releases.find((release) => release.tag_name === "v3")!
    .assets[0]!;
  const previous = server.releases.find((release) => release.tag_name === "v2")!
    .assets[0]!;
  latest.digest = "md5:" + "ff".repeat(16);

  await assert.rejects(generate(options), /latest release v3 has no digest/);
  assert.deepEqual(await readdir(out), []);

  previous.digest = latest.digest;
  latest.digest = "sha512:" + "ab".repeat(64);
  await generate(options);
  const { manifest } = await written(out);
  const version =
    manifest.resources.sample!.variants[0]!.artifacts["linux-amd64"]!.version;
  assert.equal(version.type, "static");
  assert.deepEqual(
    version.releases.map(({ version, checksum }) => [version, checksum]),
    [
      ["v3", latest.digest],
      ["v2", undefined],
    ],
  );
});

test("a latest stable release without a digest fails without writing", async (t) => {
  const server = await upstream(t);
  seed(server.releases);
  delete server.releases.find((release) => release.tag_name === "v3")!
    .assets[0]!.digest;
  const out = await output(t);

  await assert.rejects(
    generate({
      out,
      template: template(server.base),
      api: `${server.base}/api`,
      now: NOW,
    }),
    /sample\/stable\/linux-amd64: latest release v3 has no digest/,
  );
  assert.deepEqual(await readdir(out), []);
});

function assertBaseVariants(resources: ResourceManifest["resources"]): void {
  for (const [id, resource] of Object.entries(resources)) {
    if (resource.category !== "core") continue;
    const platforms = new Set([
      ...Object.keys(resource.default_variants),
      ...resource.variants.flatMap((variant) => Object.keys(variant.artifacts)),
    ]);
    const channels = resource.tags.filter((tag) => tag.group === "channel");
    assert.ok(platforms.size && channels.length, id);

    for (const platform of platforms) {
      for (const channel of channels) {
        const bases = resource.variants.filter(
          (variant) =>
            Object.hasOwn(variant.artifacts, platform) &&
            variant.tags.length === 1 &&
            variant.tags[0]!.id === channel.id,
        );
        assert.equal(bases.length, 1, id + "/" + platform + "/" + channel.id);
      }
    }
  }
}

test("the production template compiles and plans every alpha version", async () => {
  const snapshot: ManifestSnapshot = {
    observed_at: NOW.toISOString(),
    resources: {},
  };
  const version: Record<string, string> = {
    clash_rs: "0.10.11-alpha+sha.bd22442",
    meow: "alpha-3d2d196",
    mihomo: "alpha-478af2a",
    country_mmdb: "2026-11-10T04",
    geoip: "2026-11-10T04",
    geosite: "2026-11-10T04",
  };
  for (const [resourceId, resource] of Object.entries(
    config.template.resources,
  )) {
    const artifacts = new Set(
      resource.variants.flatMap((variant) =>
        Object.values(variant.artifacts).map((artifact) => artifact.artifact),
      ),
    );
    const names = (tag: string) =>
      [...artifacts].map((artifact, index) => ({
        id: String(index + 1),
        name: artifact.replaceAll("{version}", tag),
        digest: `sha256:${"ab".repeat(32)}` as const,
        updated_at: NOW.toISOString(),
      }));
    const release = (tag: string) => ({
      id: "1",
      tag,
      url: "https://api.github.com/repos/o/r/releases/1",
      assets: names(tag),
    });
    const observed = version[resourceId]!;
    snapshot.resources[resourceId] = Object.fromEntries(
      Object.entries(resource.releases).map(([sourceId, source]) => [
        sourceId,
        source.type === "history"
          ? { type: "history", releases: [release("v1.0.0")] }
          : { type: "tag", version: observed, release: release(observed) },
      ]),
    );
  }

  const manifest = compileManifest(
    config.template,
    snapshot,
    NOW.toISOString(),
  );
  using validated = validateManifest(manifest);
  assertBaseVariants(manifest.resources);
  for (const mutation of ["missing", "duplicate", "extra tag"]) {
    const core = structuredClone(manifest.resources.mihomo!);
    const base = core.variants.find((variant) => variant.id === "stable")!;
    if (mutation === "missing") delete base.artifacts["windows-x86_64"];
    if (mutation === "duplicate") core.variants.push(structuredClone(base));
    if (mutation === "extra tag")
      base.tags.push(core.tags.find((tag) => tag.group === "cpu")!);

    assert.throws(
      () => assertBaseVariants({ future: core }),
      /future\/windows-x86_64\/channel:stable/,
    );
  }

  // A composite version lists its parts in plan order, then its format.
  assert.ok(
    summarize(manifest)
      .split("\n")
      .includes(
        "| `alpha` | `linux-amd64` | `clash-rs-x86_64-unknown-linux-gnu-static-crt` | `0.10.11-alpha+sha.bd22442` (fallback) | commit: `github-api` `commits/{release}` → json `/sha`<br>stable: `github-api` `releases/latest` → json `/tag_name`<br>format `{stable}-alpha+sha.{commit}` | `github-release-metadata` → github-release-assets | parsed |",
      ),
  );
  const cores = Object.keys(config.template.resources).filter(
    (resourceId) => config.template.resources[resourceId]!.category === "core",
  );
  assert.deepEqual(cores, ["clash_rs", "meow", "mihomo"]);
  for (const [id, platform, variant, expected] of [
    [
      "meow",
      "windows-arm64",
      "stable",
      "meow-v1.0.0-aarch64-pc-windows-msvc/meow.exe",
    ],
    [
      "meow",
      "linux-amd64",
      "alpha-gnu",
      "meow-alpha-3d2d196-x86_64-unknown-linux-gnu/meow",
    ],
    [
      "mihomo",
      "windows-x86_64",
      "stable-x86-64-v3",
      "mihomo-windows-amd64-v3.exe",
    ],
    ["mihomo", "darwin-arm64", "stable", undefined],
    ["clash_rs", "windows-arm64", "stable", undefined],
  ] as const) {
    using selected = selectVariant(validated, id, platform, { id: variant });
    using download = planDownload(
      selected,
      variant.startsWith("alpha") ? { version: version[id] } : {},
    );
    assert.equal(download.value.binary, expected);
  }

  const plans = cores.map((resourceId) => {
    using selected = selectVariant(validated, resourceId, "linux-aarch64", {
      tags: ["channel:alpha"],
    });
    using plan = planVersion(selected);
    return plan.value.remote!.parts.map((part) => [
      part.name,
      part.request.canonical_url,
    ]);
  });
  assert.deepEqual(plans, [
    [
      [
        "commit",
        "https://api.github.com/repos/oxi-proxy/clash-rs/commits/latest",
      ],
      [
        "stable",
        "https://api.github.com/repos/oxi-proxy/clash-rs/releases/latest",
      ],
    ],
    [
      [
        null,
        "https://github.com/meow-rs/meow-rs/releases/expanded_assets/Prerelease-Alpha",
      ],
    ],
    [
      [
        null,
        "https://github.com/MetaCubeX/mihomo/releases/download/Prerelease-Alpha/version.txt",
      ],
    ],
  ]);

  // Design §9.4: optional builds sit beside the defaults on the platforms
  // where they differ, under the channel tag plus one cpu, libc or crt tag.
  assert.deepEqual(
    Object.fromEntries(
      Object.entries(manifest.resources).map(([resourceId, resource]) => [
        resourceId,
        resource.variants.map(
          (variant) =>
            `${variant.tag_key} ${Object.keys(variant.artifacts).join(",")}`,
        ),
      ]),
    ),
    {
      clash_rs: [
        "channel:stable windows-x86_64,windows-arm64,linux-aarch64,linux-amd64,darwin-arm64,darwin-x64",
        "channel:stable+libc:gnu linux-aarch64,linux-amd64",
        "channel:stable+libc:musl linux-amd64",
        "channel:stable+crt:static windows-x86_64,windows-arm64,darwin-arm64,darwin-x64",
        "channel:alpha windows-x86_64,windows-arm64,linux-aarch64,linux-amd64,darwin-arm64,darwin-x64",
        "channel:alpha+libc:gnu linux-aarch64,linux-amd64",
        "channel:alpha+libc:musl linux-amd64",
        "channel:alpha+crt:static windows-x86_64,windows-arm64",
      ],
      meow: [
        "channel:stable windows-x86_64,windows-arm64,linux-aarch64,linux-amd64,darwin-arm64,darwin-x64",
        "channel:stable+libc:gnu linux-aarch64,linux-amd64",
        "channel:alpha windows-x86_64,windows-arm64,linux-aarch64,linux-amd64,darwin-arm64,darwin-x64",
        "channel:alpha+libc:gnu linux-aarch64,linux-amd64",
      ],
      mihomo: [
        "channel:stable windows-x86_64,windows-arm64,linux-aarch64,linux-amd64,darwin-arm64,darwin-x64",
        "channel:stable+cpu:x86-64-v3 windows-x86_64,linux-amd64,darwin-x64",
        "channel:alpha windows-x86_64,windows-arm64,linux-aarch64,linux-amd64,darwin-arm64,darwin-x64",
        "channel:alpha+cpu:x86-64-v3 windows-x86_64,linux-amd64,darwin-x64",
      ],
      // Design §9.9: one untagged variant whose `any` artifact covers every
      // platform.
      country_mmdb: [
        " windows-x86_64,windows-arm64,linux-aarch64,linux-amd64,darwin-arm64,darwin-x64",
      ],
      geoip: [
        " windows-x86_64,windows-arm64,linux-aarch64,linux-amd64,darwin-arm64,darwin-x64",
      ],
      geosite: [
        " windows-x86_64,windows-arm64,linux-aarch64,linux-amd64,darwin-arm64,darwin-x64",
      ],
    },
  );

  // Every platform gets the same geodata file, versioned by the hour the
  // `latest` release was published.
  for (const [resourceId, artifact] of [
    ["country_mmdb", "country.mmdb"],
    ["geoip", "geoip.dat"],
    ["geosite", "geosite.dat"],
  ] as const) {
    assert.equal(manifest.resources[resourceId]!.category, "geodata");
    using selected = selectVariant(validated, resourceId, "darwin-arm64", {});
    assert.equal(selected.value.artifacts["darwin-arm64"]!.artifact, artifact);
    using plan = planVersion(selected);
    assert.deepEqual(
      plan.value.remote!.parts.map((part) => part.request.canonical_url),
      [
        "https://api.github.com/repos/MetaCubeX/meta-rules-dat/releases/tags/latest",
      ],
    );
    const body = JSON.stringify({ published_at: "2026-11-10T04:16:11Z" });
    assert.equal(finishVersion(plan, [{ body, headers: [] }]), "2026-11-10T04");
  }

  // Hosts pick an optional build by its exact tags; the default needs none.
  const pick = (
    resourceId: string,
    platform: SupportedPlatform,
    tags?: string[],
  ) => {
    using selected = selectVariant(
      validated,
      resourceId,
      platform,
      tags ? { tags } : {},
    );
    return `${selected.value.id} ${selected.value.artifacts[platform]!.artifact}`;
  };
  assert.equal(
    pick("mihomo", "linux-amd64"),
    "stable mihomo-linux-amd64-v2-{version}.gz",
  );
  assert.equal(
    pick("mihomo", "linux-amd64", ["channel:alpha"]),
    "alpha mihomo-linux-amd64-v2-{version}.gz",
  );
  assert.equal(
    pick("mihomo", "linux-amd64", ["channel:stable", "cpu:x86-64-v3"]),
    "stable-x86-64-v3 mihomo-linux-amd64-v3-{version}.gz",
  );
  assert.equal(
    pick("clash_rs", "linux-aarch64", ["channel:alpha", "libc:gnu"]),
    "alpha-gnu clash-rs-aarch64-unknown-linux-gnu",
  );
  assert.equal(
    pick("clash_rs", "windows-arm64", ["channel:stable", "crt:static"]),
    "stable-static-crt clash-rs-aarch64-pc-windows-msvc-static-crt.exe",
  );
  // An optional build missing on a platform is rejected, never substituted.
  assert.throws(
    () => pick("mihomo", "linux-aarch64", ["channel:stable", "cpu:x86-64-v3"]),
    (error: unknown) =>
      error instanceof ManifestRuntimeError &&
      error.code === "resolve.tags_rejected",
  );

  // The recorded GitHub API responses (conformance fixtures) give the same
  // Clash Rust alpha version as clash-nyanpasu.
  const fixtures = fileURLToPath(
    new URL("../../conformance/fixtures/github-api/", import.meta.url),
  );
  using selected = selectVariant(validated, "clash_rs", "linux-amd64", {
    tags: ["channel:alpha"],
  });
  using plan = planVersion(selected);
  const responses = await Promise.all(
    plan.value.remote!.parts.map(async (part) => ({
      body: await readFile(
        join(
          fixtures,
          `clash-rs-${part.name === "commit" ? "commits" : "releases"}-latest.txt`,
        ),
        "utf8",
      ),
      headers: [],
    })),
  );
  assert.equal(finishVersion(plan, responses), version.clash_rs);

  // Each optional alpha build reads its own asset name: on an asset page where
  // the musl and glibc builds come from different commits, the glibc variant
  // reports the glibc commit and the default the musl one.
  const page = {
    body: [
      '<a href="/meow-rs/meow-rs/releases/download/Prerelease-Alpha/meow-alpha-1111111-x86_64-unknown-linux-musl.tar.gz">',
      '<a href="/meow-rs/meow-rs/releases/download/Prerelease-Alpha/meow-alpha-2222222-x86_64-unknown-linux-gnu.tar.gz">',
    ].join("\n"),
    headers: [],
  };
  const meowAlpha = (tags: string[]) => {
    using selected = selectVariant(validated, "meow", "linux-amd64", { tags });
    using plan = planVersion(selected);
    return finishVersion(plan, [page]);
  };
  assert.equal(meowAlpha(["channel:alpha"]), "alpha-1111111");
  assert.equal(meowAlpha(["channel:alpha", "libc:gnu"]), "alpha-2222222");
});

test("summary.md lists every artifact with its version, source and kind", async (t) => {
  const server = await upstream(t);
  seed(server.releases);
  const out = await output(t);
  await generate({
    out,
    template: template(server.base),
    api: `${server.base}/api`,
    now: NOW,
  });
  assert.equal(
    await readFile(join(out, "summary.md"), "utf8"),
    [
      "# Resource manifest summary",
      "",
      "Manifest 2.0, updated 2026-11-09T12:00:00.000Z. Generated from `resources.json`; this summary and snapshot.json are unsigned.",
      "",
      "## Sample (`sample`)",
      "",
      "Registry `release`, owner `o`, repo `r`.",
      "",
      "| Variant | Platform | Artifact | Version | Version source | Checksum | Kind |",
      "| --- | --- | --- | --- | --- | --- | --- |",
      "| `stable` (default) | `windows-x86_64` | `pkg-{version}-win.zip` | `v3` (1 release) | static history | release digests | authoritative |",
      "| `stable` (default) | `linux-amd64` | `pkg-{version}-linux.gz` | `v3` (2 releases) | static history | release digests | authoritative |",
      "| `alpha` | `windows-x86_64` | `pkg-{version}-win.zip` | `alpha-1` (fallback) | `release` `version-{platform}.txt` → text | none | none |",
      "| `alpha` | `linux-amd64` | `pkg-{version}-linux.gz` | `alpha-1` (fallback) | `release` `version-{platform}.txt` → text | none | none |",
      "",
    ].join("\n"),
  );
});

test("summary cells keep table syntax for any manifest string", () => {
  // Pointers may hold any character; registry names and versions are free text.
  const hostile = "a\\|b\n`c`<d>&e";
  const encoded = "<code>a&#92;&#124;b&#10;&#96;c&#96;&#60;d&#62;&#38;e</code>";
  const manifest: ResourceManifest = {
    manifest_version: "2.0",
    registries: {},
    mirrors: {},
    resources: {
      [hostile]: {
        name: hostile,
        category: "core",
        registry: hostile,
        source: { [hostile]: hostile },
        tags: [],
        default_variants: {},
        variants: [
          {
            id: hostile,
            tag_key: "",
            name: "V",
            tags: [],
            artifacts: {
              "linux-amd64": {
                artifact: hostile,
                version: {
                  type: "remote",
                  fallback: { version: hostile },
                  latest: {
                    resource: { registry: hostile, artifact: hostile },
                    parser: { type: "json", pointer: hostile },
                  },
                },
              },
            },
          },
        ],
      },
    },
  };
  const lines = summarize(manifest).trimEnd().split("\n");
  const rows = lines.filter((line) => line.startsWith("|"));
  assert.equal(rows.length, 3);
  // Seven cells: eight delimiters, no escaped pipe or backslash.
  for (const row of rows) {
    assert.equal(row.split("|").length - 1, 8, row);
    assert.doesNotMatch(row, /\\/, row);
  }
  assert.deepEqual(rows[2]!.split(" | "), [
    `| ${encoded}`,
    "`linux-amd64`",
    encoded,
    `${encoded} (fallback)`,
    `${encoded} ${encoded} → json ${encoded}`,
    "none",
    "none |",
  ]);
  assert.deepEqual(lines.slice(4, 7), [
    `## ${encoded.slice(6, -7)} (${encoded})`,
    "",
    `Registry ${encoded}, ${encoded.slice(6, -7)} ${encoded}.`,
  ]);
});
