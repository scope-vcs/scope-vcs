const GALLERY_README: &str = r#"# Dependency warning gallery

This repository is a deterministic local-development fixture for dependency visibility analysis.
`/internal` is private and every other path is public.

Expected observations:

- The headline reports 7 affected public source files, backed by 8 distinct public-to-private source/target pairs, with no analysis gaps.
- `src/chain/a.ts` imports public `b.ts`, while `b.ts` imports private `c.ts`. Only the `b.ts` to `c.ts` edge is a warning. The duplicate relative and `@private/*` alias imports collapse to one source/target edge.
- Type-only imports, an unused namespace import, a re-export, a side-effect import, literal CommonJS `require`, and literal dynamic `import()` each cross from public source to private target.
- `src/type-consumer.ts` reaches two private type modules from one source, exercising a warning with multiple targets.
- The re-export case uses deliberately long source and target paths.
- The `node:path` built-in import is external and does not produce a repository edge.
"#;

const CLEAN_README: &str = r#"# Clean dependency graph

This local-development fixture has all safe visibility combinations and should report no warnings or analysis gaps:

- public source to public target
- private source to private target
- private source to public target

`/internal` is private and every other path is public.
"#;

const INCOMPLETE_README: &str = r#"# Incomplete dependency analysis

This local-development fixture keeps one known public-to-private warning while also exercising incomplete analysis:

- `src/known-warning.ts` imports `internal/private.ts`.
- `src/missing.ts` names a literal module that is not in the repository.
- `src/runtime-dynamic.ts` uses nonliteral dynamic `import()` and `require()` calls.
- `src/malformed.ts` is intentionally malformed source.

The useful result is partial: one affected public source and its warning pair remain visible alongside 4 gap records from the three incomplete source files (the runtime-dynamic file contributes two).
"#;

const UNSUPPORTED_README: &str = r#"# Unsupported source gallery

This local-development fixture contains Rust source only. Dependency analysis should finish without warnings or JavaScript/TypeScript analysis gaps and identify the two `.rs` source files as unsupported.

`/internal` is private and every other path is public.
"#;

const TSCONFIG: &str = r#"{
  "compilerOptions": {
    "baseUrl": ".",
    "paths": {
      "@private/*": ["internal/*"]
    }
  }
}
"#;

type SeedFile = (&'static str, &'static str);

pub(super) struct SeedRepository {
    pub(super) name: &'static str,
    pub(super) files: &'static [SeedFile],
}

const GALLERY_FILES: &[SeedFile] = &[
    ("/README.md", GALLERY_README),
    ("/tsconfig.json", TSCONFIG),
    (
        "/src/chain/a.ts",
        "import { value } from './b'\nexport const result = value\n",
    ),
    (
        "/src/chain/b.ts",
        "import { secret } from '../../internal/chain/c'\nimport { secret as aliasedSecret } from '@private/chain/c'\nexport const value = secret + aliasedSecret\n",
    ),
    ("/internal/chain/c.ts", "export const secret = 21\n"),
    (
        "/src/type-consumer.ts",
        "import type { Token } from '../internal/types/token'\nimport type { Profile } from '../internal/types/profile'\nexport type Session = { token: Token; profile: Profile }\n",
    ),
    ("/internal/types/token.ts", "export type Token = string\n"),
    (
        "/internal/types/profile.ts",
        "export interface Profile { name: string }\n",
    ),
    (
        "/src/namespace.ts",
        "import * as privateFlags from '../internal/namespace-secret'\nexport const visible = true\n",
    ),
    (
        "/internal/namespace-secret.ts",
        "export const privateFlag = true\n",
    ),
    (
        "/src/features/with-a-deliberately-long-directory-name/exports/with-an-equally-long-public-filename.ts",
        "export { internalReleaseName } from '../../../../internal/features/with-a-deliberately-long-directory-name/releases/with-an-equally-long-private-filename'\n",
    ),
    (
        "/internal/features/with-a-deliberately-long-directory-name/releases/with-an-equally-long-private-filename.ts",
        "export const internalReleaseName = 'hidden'\n",
    ),
    (
        "/src/bootstrap.ts",
        "import '../internal/register-secret'\nexport const bootstrapped = true\n",
    ),
    (
        "/internal/register-secret.ts",
        "globalThis.__scopeFixtureRegistered = true\n",
    ),
    (
        "/src/legacy.cjs",
        "const secret = require('../internal/legacy-secret.cjs')\nmodule.exports = secret\n",
    ),
    (
        "/internal/legacy-secret.cjs",
        "module.exports = { value: 'private' }\n",
    ),
    (
        "/src/lazy.ts",
        "export async function loadSecret() {\n  return import('../internal/lazy-secret')\n}\n",
    ),
    (
        "/internal/lazy-secret.ts",
        "export const lazySecret = 'private'\n",
    ),
    (
        "/src/external.ts",
        "import path from 'node:path'\nexport const separator = path.sep\n",
    ),
];

const CLEAN_FILES: &[SeedFile] = &[
    ("/README.md", CLEAN_README),
    (
        "/src/public-entry.ts",
        "import { publicValue } from './public-value'\nexport const result = publicValue + 1\n",
    ),
    ("/src/public-value.ts", "export const publicValue = 1\n"),
    (
        "/internal/private-entry.ts",
        "import { privateValue } from './private-value'\nimport { publicValue } from '../src/public-value'\nexport const result = privateValue + publicValue\n",
    ),
    (
        "/internal/private-value.ts",
        "export const privateValue = 2\n",
    ),
];

const INCOMPLETE_FILES: &[SeedFile] = &[
    ("/README.md", INCOMPLETE_README),
    (
        "/src/known-warning.ts",
        "import { privateValue } from '../internal/private'\nexport const exposed = privateValue\n",
    ),
    (
        "/internal/private.ts",
        "export const privateValue = 'private'\n",
    ),
    (
        "/src/missing.ts",
        "import { missing } from './does-not-exist'\nexport const value = missing\n",
    ),
    (
        "/src/runtime-dynamic.ts",
        "declare const moduleName: string\nexport const dynamicallyLoaded = import(moduleName)\nexport const requiredAtRuntime = require(moduleName)\n",
    ),
    (
        "/src/malformed.ts",
        "import { broken from './never-resolves'\nexport const nope = )\n",
    ),
];

const UNSUPPORTED_FILES: &[SeedFile] = &[
    ("/README.md", UNSUPPORTED_README),
    (
        "/src/main.rs",
        "mod private;\nfn main() { println!(\"fixture\"); }\n",
    ),
    (
        "/internal/private.rs",
        "pub const SECRET: &str = \"private\";\n",
    ),
];

pub(super) const REPOSITORIES: &[SeedRepository] = &[
    SeedRepository {
        name: "dependency-gallery",
        files: GALLERY_FILES,
    },
    SeedRepository {
        name: "dependency-clean",
        files: CLEAN_FILES,
    },
    SeedRepository {
        name: "dependency-incomplete",
        files: INCOMPLETE_FILES,
    },
    SeedRepository {
        name: "dependency-unsupported",
        files: UNSUPPORTED_FILES,
    },
];
