import assert from "node:assert/strict";
import test from "node:test";

import {
  applyCreationOperations,
  assertConfigurationReady,
  desiredMediaState,
  generateStagingSecrets,
  normalizeLiveServiceConfig,
  normalizeLiveVariables,
  planMediaReconcile,
} from "./reconcile-media.mjs";

function manifest() {
  return {
    railway: {
      projectId: "project",
      regionId: "us-east4-eqdc4a",
    },
    environments: {
      production: { environmentId: "production", environmentName: "production" },
      staging: {
        environmentId: "staging",
        environmentName: "staging",
        webDomain: "scope-web-staging.up.railway.app",
      },
    },
    services: {
      api: { id: "api", name: "scope-api" },
      "media-worker": { id: null, name: "scope-media-worker" },
    },
    mediaResources: {
      bucket: { id: null, name: "scope-request-media", region: "iad" },
    },
  };
}

function desired() {
  return desiredMediaState(
    manifest(),
    "staging",
    `ghcr.io/scope-vcs/scope-media-worker@sha256:${"a".repeat(64)}`,
  );
}

function bucketVariables(bucketName = "scope-request-media") {
  return {
    SCOPE_MEDIA_BUCKET_NAME: `\${{${bucketName}.BUCKET}}`,
    SCOPE_MEDIA_BUCKET_ENDPOINT: `\${{${bucketName}.ENDPOINT}}`,
    SCOPE_MEDIA_BUCKET_ACCESS_KEY_ID: `\${{${bucketName}.ACCESS_KEY_ID}}`,
    SCOPE_MEDIA_BUCKET_SECRET_ACCESS_KEY: `\${{${bucketName}.SECRET_ACCESS_KEY}}`,
    SCOPE_MEDIA_BUCKET_REGION: `\${{${bucketName}.REGION}}`,
  };
}

function variables(bucketName = "scope-request-media") {
  return {
    DATABASE_URL: "${{scope-postgres.DATABASE_URL}}",
    ...bucketVariables(bucketName),
  };
}

function convergedState() {
  const wanted = desired();
  const state = {
    projectId: "project",
    environmentId: "staging",
    environmentName: "staging",
    buckets: [{ id: "bucket", name: "scope-request-media" }],
    services: [
      {
        id: "api",
        name: "scope-api",
        variables: {
          ...bucketVariables(),
          SCOPE_MEDIA_ENCRYPTION_KEY: "${{scope-media-worker.SCOPE_MEDIA_ENCRYPTION_KEY}}",
        },
        variableMetadata: [],
      },
      {
        id: "worker",
        name: "scope-media-worker",
        variables: { ...variables(), SCOPE_MEDIA_ENCRYPTION_KEY: "<sealed>" },
        variableMetadata: [{ name: "SCOPE_MEDIA_ENCRYPTION_KEY", isSealed: true }],
        config: wanted.services.worker.config,
        domains: [],
      },
    ],
  };
  state.projectBuckets = state.buckets.map(({ id, name }) => ({ id, name }));
  state.projectServices = state.services.map(({ id, name }) => ({ id, name }));
  return state;
}

test("plans exactly one of each missing resource and repeats without duplicates", () => {
  const empty = {
    projectId: "project",
    environmentId: "staging",
    environmentName: "staging",
    projectBuckets: [],
    projectServices: [{ id: "api", name: "scope-api" }],
    buckets: [],
    services: [{ id: "api", name: "scope-api", variables: {}, variableMetadata: [] }],
  };
  const first = planMediaReconcile(desired(), empty);
  assert.deepEqual(
    first.operations.filter(({ action }) => action.startsWith("create")),
    [
      { action: "createBucket", name: "scope-request-media", region: "iad" },
      { action: "createService", role: "worker", name: "scope-media-worker" },
    ],
  );
  assert.deepEqual(planMediaReconcile(desired(), empty), first);
  assert.deepEqual(planMediaReconcile(desired(), convergedState()), {
    blockers: [],
    manualActions: [],
    operations: [],
  });
});

test("rejects duplicate names and requires sealed production secrets", () => {
  const state = convergedState();
  state.services.push({ ...state.services[1], id: "duplicate" });
  assert.throws(() => planMediaReconcile(desired(), state), /Multiple Railway service instances/);

  const productionDesired = desiredMediaState(
    manifest(),
    "production",
    `ghcr.io/scope-vcs/scope-media-worker@sha256:${"a".repeat(64)}`,
  );
  const unsealed = convergedState();
  unsealed.environmentId = "production";
  unsealed.environmentName = "production";
  unsealed.services.find(({ name }) => name === "scope-media-worker").variableMetadata[0].isSealed = false;
  assert.deepEqual(planMediaReconcile(productionDesired, unsealed).manualActions, [
    "seal scope-media-worker.SCOPE_MEDIA_ENCRYPTION_KEY",
  ]);
});

test("attaches project resources that have no instance in the target environment", () => {
  const state = convergedState();
  state.buckets = [];
  state.services = state.services.filter(({ name }) => !name.startsWith("scope-media"));
  const result = planMediaReconcile(desired(), state);
  assert.deepEqual(result.blockers, []);
  assert.deepEqual(result.operations, [
    { action: "attachBucket", id: "bucket", name: "scope-request-media", region: "iad" },
    { action: "attachService", role: "worker", id: "worker", name: "scope-media-worker" },
  ]);
});

test("recorded identities absent from the project block replacement creation", () => {
  const wanted = desired();
  wanted.bucket.id = "recorded-bucket";
  wanted.services.worker.id = "recorded-worker";
  const state = convergedState();
  state.buckets = [];
  state.projectBuckets = [];
  state.services = state.services.filter(({ name }) => name !== "scope-media-worker");
  state.projectServices = state.projectServices.filter(({ name }) => name !== "scope-media-worker");
  const result = planMediaReconcile(wanted, state);
  assert.deepEqual(result.blockers, [
    "manifest bucket recorded-bucket is absent from the Railway project",
    "manifest service scope-media-worker (recorded-worker) is absent from the Railway project",
  ]);
  assert.deepEqual(result.operations, []);
});

test("post-creation drift blocks configuration", () => {
  assert.throws(
    () => assertConfigurationReady({ blockers: ["wrong identity"], operations: [] }),
    /topology drift remains: wrong identity/,
  );
  assert.throws(
    () => assertConfigurationReady({ blockers: [], operations: [{ action: "attachService", name: "scope-media-worker" }] }),
    /topology operations remain: attachService scope-media-worker/,
  );
  assert.doesNotThrow(() => assertConfigurationReady({
    blockers: [],
    operations: [{ action: "setVariable", name: "SCOPE_MEDIA_ENCRYPTION_KEY" }],
  }));
});

test("verification requires real manifest IDs", () => {
  const result = planMediaReconcile(desired(), convergedState(), { requireManifestIds: true });
  assert.deepEqual(result.blockers, [
    "manifest media bucket ID is not recorded",
    "manifest media worker service ID is not recorded",
  ]);
});

test("creation failure rolls back only resources created by this apply", async () => {
  const calls = [];
  const adapter = {
    async createBucket({ name }) { calls.push(`create:${name}`); return { id: "bucket" }; },
    async createService({ name }) {
      calls.push(`create:${name}`);
      if (name === "scope-media-worker") throw new Error("injected create failure");
      return { id: "other" };
    },
    async deleteBucket({ name }) { calls.push(`delete:${name}`); },
    async deleteService({ name }) { calls.push(`delete:${name}`); },
  };
  const operations = [
    { action: "createBucket", name: "scope-request-media" },
    { action: "createService", name: "scope-media-worker" },
  ];
  await assert.rejects(applyCreationOperations(operations, adapter), /injected create failure/);
  assert.deepEqual(calls, [
    "create:scope-request-media",
    "create:scope-media-worker",
    "delete:scope-request-media",
  ]);
});

test("attachment failure detaches only target-environment instances", async () => {
  const calls = [];
  const adapter = {
    async attachBucket({ name, id }) { calls.push(`attach:${name}`); return { id }; },
    async attachService({ name, id }) {
      calls.push(`attach:${name}`);
      if (name === "scope-media-worker") throw new Error("injected attach failure");
      return { id };
    },
    async detachBucket({ name }) { calls.push(`detach:${name}`); },
    async detachService({ name }) { calls.push(`detach:${name}`); },
  };
  await assert.rejects(applyCreationOperations([
    { action: "attachBucket", id: "bucket", name: "scope-request-media" },
    { action: "attachService", id: "worker", name: "scope-media-worker" },
  ], adapter), /injected attach failure/);
  assert.deepEqual(calls, [
    "attach:scope-request-media",
    "attach:scope-media-worker",
    "detach:scope-request-media",
  ]);
});

test("worker source accepts only the reviewed digest-pinned GHCR image", () => {
  assert.throws(
    () => desiredMediaState(manifest(), "staging", "ghcr.io/scope-vcs/scope-media-worker:latest"),
    /pinned by sha256 digest/,
  );
});

test("fresh staging plans one key generation operation without exposing values", () => {
  const state = convergedState();
  const worker = state.services.find(({ name }) => name === "scope-media-worker");
  delete worker.variables.SCOPE_MEDIA_ENCRYPTION_KEY;
  worker.variableMetadata = [];
  const plan = planMediaReconcile(desired(), state);
  assert.deepEqual(plan.blockers, []);
  assert.deepEqual(plan.manualActions, []);
  assert.deepEqual(plan.operations.filter(({ action }) => action === "generateStagingSecrets"), [{
    action: "generateStagingSecrets",
    services: { api: "api", worker: "worker" },
  }]);
});

test("staging repair copies a surviving API key to the worker before switching API to a reference", () => {
  const state = convergedState();
  const api = state.services.find(({ name }) => name === "scope-api");
  const worker = state.services.find(({ name }) => name === "scope-media-worker");
  api.variables.SCOPE_MEDIA_ENCRYPTION_KEY = "surviving-key";
  delete worker.variables.SCOPE_MEDIA_ENCRYPTION_KEY;
  worker.variableMetadata = [];

  const plan = planMediaReconcile(desired(), state);
  assert.deepEqual(plan.blockers, []);
  assert.deepEqual(plan.manualActions, []);
  assert.equal(plan.operations.some(({ action }) => action === "generateStagingSecrets"), false);
  assert.deepEqual(plan.operations, [
    {
      action: "setVariable",
      serviceId: "worker",
      serviceName: "scope-media-worker",
      name: "SCOPE_MEDIA_ENCRYPTION_KEY",
      value: "surviving-key",
    },
    {
      action: "setVariable",
      serviceId: "api",
      serviceName: "scope-api",
      name: "SCOPE_MEDIA_ENCRYPTION_KEY",
      value: "${{scope-media-worker.SCOPE_MEDIA_ENCRYPTION_KEY}}",
    },
  ]);
});

test("staging blocks when API and worker hold conflicting literal encryption keys", () => {
  const state = convergedState();
  const api = state.services.find(({ name }) => name === "scope-api");
  api.variables.SCOPE_MEDIA_ENCRYPTION_KEY = "different-key";
  const plan = planMediaReconcile(desired(), state);
  assert.deepEqual(plan.blockers, [
    "scope-api and scope-media-worker hold different SCOPE_MEDIA_ENCRYPTION_KEY values",
  ]);
});

test("production never plans automatic key generation", () => {
  const state = convergedState();
  state.environmentId = "production";
  state.environmentName = "production";
  const worker = state.services.find(({ name }) => name === "scope-media-worker");
  delete worker.variables.SCOPE_MEDIA_ENCRYPTION_KEY;
  worker.variableMetadata = [];
  const productionDesired = desiredMediaState(
    manifest(),
    "production",
    `ghcr.io/scope-vcs/scope-media-worker@sha256:${"a".repeat(64)}`,
  );

  const plan = planMediaReconcile(productionDesired, state);

  assert.equal(plan.operations.some(({ action }) => action === "generateStagingSecrets"), false);
  assert.deepEqual(plan.manualActions, ["set and seal scope-media-worker.SCOPE_MEDIA_ENCRYPTION_KEY"]);
});

test("staging key generates a 32-byte encryption key on the worker", async () => {
  const values = [];
  await generateStagingSecrets(
    { api: "api", worker: "worker" },
    async (serviceId, name, value) => values.push({ serviceId, name, value }),
  );
  assert.deepEqual(values.map(({ serviceId, name }) => ({ serviceId, name })), [
    { serviceId: "worker", name: "SCOPE_MEDIA_ENCRYPTION_KEY" },
  ]);
  assert.equal(Buffer.from(values[0].value, "base64").length, 32);
});

test("normalizes Railway's nested deploy config and omitted platform restart defaults", () => {
  assert.deepEqual(normalizeLiveServiceConfig({
    deploy: {
      healthcheckPath: "/readyz",
      healthcheckTimeout: 60,
      multiRegionConfig: { region: { numReplicas: 1 } },
    },
    source: { image: `ghcr.io/scope-vcs/scope-media-worker@sha256:${"a".repeat(64)}` },
  }), {
    healthcheckPath: "/readyz",
    healthcheckTimeout: 60,
    multiRegionConfig: { region: { numReplicas: 1 } },
    restartPolicyMaxRetries: 10,
    restartPolicyType: "ON_FAILURE",
    source: { image: `ghcr.io/scope-vcs/scope-media-worker@sha256:${"a".repeat(64)}` },
  });
});

test("unwraps raw Railway variable references without resolving them", () => {
  assert.deepEqual(normalizeLiveVariables({
    DATABASE_URL: { value: "${{scope-postgres.DATABASE_URL}}" },
    SIMPLE: "value",
  }), {
    DATABASE_URL: "${{scope-postgres.DATABASE_URL}}",
    SIMPLE: "value",
  });
});

test("production reconciliation requires a pinned worker image before reading live state", () => {
  assert.throws(() => desiredMediaState(manifest(), "production"), /requires --worker-image/);
});
