# Repository scripts

TypeScript automation runs directly on Node.js >= 24.2 using Node built-ins and the workspace packages. The publication tool uses the locked esbuild version to bundle the trusted runtime.
Run tasks from the repository root. The root `package.json` is the task catalog;
there is no separate scripts workspace package.

| Task                         | What it does                                                                                                               |
| ---------------------------- | -------------------------------------------------------------------------------------------------------------------------- |
| `pnpm run build:wasm`        | Checks the wasm-bindgen CLI version against Cargo.lock, builds the locked release wasm target, and generates runtime glue. |
| `pnpm run build:publisher`   | Bundle the publisher and pinned wasm for clean signing and pushing jobs.                                                   |
| `pnpm run generate:manifest` | Capture the production template as unsigned data in target/candidate.                                                      |
| `pnpm run build:site`        | Build the viewer and package it with the latest verified manifest branch, when present.                                    |
| `pnpm run build:viewer`      | Builds wasm, then the manifest viewer into `packages/manifest-viewer/dist/`.                                               |
| `pnpm run dev:viewer`        | Builds wasm, then serves the manifest viewer with hot reload at `http://localhost:4321/resources-manifest/`.               |
| `pnpm run generate:schema`   | Runs the Rust schema generator and formats metadata types, version constants, schemas, and runtime types.                  |
| `pnpm run check:generated`   | Regenerates outputs and rejects tracked changes or untracked files in the generated targets.                               |
| `pnpm run check:conformance` | Builds wasm, runs the five Rust corpus runners and the Node runner, and checks executed case-name parity.                  |
| `pnpm run check`             | Runs formatting, lint, and TypeScript checks.                                                                              |
| `pnpm run fmt`               | Formats the repository with Prettier, respecting `.prettierignore`.                                                        |
| `pnpm run fmt:check`         | Checks formatting with Prettier.                                                                                           |
| `pnpm run lint`              | Runs Oxlint.                                                                                                               |
| `pnpm run typecheck`         | Builds wasm, runs the shared TypeScript configuration with no emit, then the viewer's `svelte-check`.                      |
| `pnpm run test:publish`      | Exercises branch staging against a local bare repository.                                                                  |
| `pnpm run test`              | Builds wasm and runs `packages/*/*_test.ts` with Node's test runner, including runtime conformance.                        |

Source lives under `src/wasm/`, `src/conformance/`, `src/generate/`, and `src/publish/`.
`src/shared/repo-paths.ts` owns source-relative repository path resolution.
See [Repository scripts](../docs/development/scripts.md) for organization and
verification rules and [Testing and review](../docs/development/testing.md) for
Rust checks and toolchain prerequisites.

## Publication and key rotation

Publication stays off until an administrator completes these steps. No
production public key is included in the initial workflow.

1. Review the locked dependencies and pinned actions. Protect main, require
   reviews for workflow, template, publisher and key changes, and require the
   Verify job. Restrict updates of the manifest branch to the publisher.
   Confirm read-only default workflow permissions and disable force pushes.
2. Use a separate staging repository with the same branch rules, adjusting
   the repository guard and push destination there. Create a protected
   `manifest-signing` environment restricted to main, with required reviewers
   and no self-approval. Exercise approval, refusal, a non-main dispatch,
   tampered artifacts, wrong keys and a failed deployment using disposable
   keys only. Never grant signing secrets to pull requests or repository-wide
   jobs. The local `pnpm run test:publish` uses public test fixtures.
3. Generate an independent manifest key and an offline backup. Keep the backup
   private key offline. Ship both public keys to the application and privileged
   service before switching the online key. Commit only the active public key
   at `packages/manifest-generator/manifest.pub`. Check its fingerprint with
   both consumers. Do not reuse an application-update key.
4. After the hardened workflow and SHA-2 gate land and the staging rehearsal
   succeeds, configure the production environment with the same restrictions.
   Store the encrypted key and passphrase only as environment secrets
   `MANIFEST_SIGNING_KEY` and `MANIFEST_SIGNING_PASSPHRASE`. Enable the
   repository variable `MANIFEST_PUBLISH_ENABLED=true` last. Dispatch on main
   and independently verify the branch, deployed pair and downloader output.
5. For rotation, expand both consumers' trust sets first. Switch the pinned
   public key and signing environment together while scheduling is disabled,
   then verify a new publication. Remove the retired key in both consumers
   and prove new installs and first privileged imports reject it. Rehearse
   this overlap, switch and revocation in staging. On compromise, disable
   publication and revoke the old key in clients immediately. Already
   confirmed copies continue to use their stored executable SHA-256.

The separate read-only tools job bundles the trusted template, verifier and
wasm. The generator has read access only. The signer receives same-run
artifacts by ID and recompiles the snapshot before signing. Only the publisher
can push. It verifies the exact Git blobs and retains the current commit when
only observation time changed and the existing publication still verifies.
Only `resources.json` is authenticated by `resources.json.minisig`.
`snapshot.json` and `summary.md` are unsigned review aids.
