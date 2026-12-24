#!/usr/bin/env node

import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const PULL_REQUEST_TARGETS = new Set([
  "x86_64-unknown-linux-gnu",
  "x86_64-pc-windows-msvc",
]);

const APPLE_SILICON_TARGET = "aarch64-apple-darwin";

const TARGETS_BY_MODE = {
  "pull-request": ({ triple }) => PULL_REQUEST_TARGETS.has(triple),
  release: ({ triple }) => triple !== APPLE_SILICON_TARGET,
  "release-apple-silicon": ({ triple }) => triple === APPLE_SILICON_TARGET,
};

export function selectCliDistributionTargets(configuration, mode) {
  if (!Array.isArray(configuration?.targets) || configuration.targets.length === 0) {
    throw new Error("CLI distribution configuration must contain a non-empty targets array");
  }
  if (!Object.hasOwn(TARGETS_BY_MODE, mode)) {
    throw new Error(`Unknown CLI distribution mode: ${mode}`);
  }

  const targets = configuration.targets.filter(TARGETS_BY_MODE[mode]);
  if (targets.length === 0) {
    throw new Error(`CLI distribution mode ${mode} selected no targets`);
  }
  const profile = mode === "pull-request" ? "release-check" : "release";

  return {
    include: targets.map(({ triple, executable, ...target }) => ({
      ...target,
      target: triple,
      profile,
      binary: `target/${triple}/${profile}/${executable}`,
    })),
  };
}

export function selectNativeArtifactChecks(plan) {
  const include = plan.include.filter(({ native_runner }) => native_runner);
  return include.length === 0 ? null : { include };
}

export function workflowOutputs(configuration, mode) {
  const plan = selectCliDistributionTargets(configuration, mode);
  const nativeChecks = selectNativeArtifactChecks(plan);
  return [
    `matrix=${JSON.stringify(plan)}`,
    `native_checks=${nativeChecks ? JSON.stringify(nativeChecks) : ""}`,
  ].join("\n");
}

function argument(name, fallback = "") {
  const index = process.argv.indexOf(name);
  return index === -1 ? fallback : process.argv[index + 1] ?? fallback;
}

function main() {
  const targetsPath = argument("--targets", "cli/distribution/targets.json");
  const mode = argument("--mode");
  const configuration = JSON.parse(readFileSync(targetsPath, "utf8"));
  process.stdout.write(`${workflowOutputs(configuration, mode)}\n`);
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) main();
