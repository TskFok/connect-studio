import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { parse as parseYaml } from "yaml";

const rootDir = dirname(dirname(fileURLToPath(import.meta.url)));
const configPath = join(rootDir, ".github", "release-drafter.yml");
const workflowPath = join(rootDir, ".github", "workflows", "release-drafter.yml");
const releaseWorkflowPath = join(rootDir, ".github", "workflows", "release.yml");
const ciWorkflowPath = join(rootDir, ".github", "workflows", "ci.yml");

const COMMIT_TYPES = [
  "feat",
  "fix",
  "refactor",
  "chore",
  "ci",
  "build",
  "docs",
  "test",
];

test("release-drafter.yml parses and covers all commit types", () => {
  const config = readFileSync(configPath, "utf8");
  const parsed = parseYaml(config);

  assert.equal(parsed["name-template"], "Connect Studio v$RESOLVED_VERSION");
  assert.equal(parsed["tag-template"], "v$RESOLVED_VERSION");

  for (const type of COMMIT_TYPES) {
    assert.match(config, new RegExp(`label: "${type}"`));
    assert.match(config, new RegExp(`'/\\^${type}`));
  }

  assert.match(config, /skip-changelog/);
  assert.match(config, /多平台安装包见本 Release 附件/);
});

test("release-drafter workflow parses and uses v7 actions", () => {
  const workflow = readFileSync(workflowPath, "utf8");
  const parsed = parseYaml(workflow);

  assert.equal(parsed.name, "Release Drafter");
  assert.match(workflow, /release-drafter\/release-drafter@v7/);
  assert.match(workflow, /release-drafter\/release-drafter\/autolabeler@v7/);
  assert.match(workflow, /branches: \[master, main\]/);
});

test("release workflow publishes only after CI and all builds succeed", () => {
  const { jobs } = parseYaml(readFileSync(releaseWorkflowPath, "utf8"));
  const ci = parseYaml(readFileSync(ciWorkflowPath, "utf8"));

  assert.equal(jobs.ci.uses, "./.github/workflows/ci.yml");
  assert.ok("workflow_call" in ci.on);
  assert.ok(jobs.draft.needs.includes("ci"));
  assert.ok(jobs.build.needs.includes("draft"));
  assert.ok(jobs.publish.needs.includes("build"));

  const drafter = jobs.draft.steps.find((step) => step.id === "drafter");
  assert.equal(drafter.with.publish, false);
  const upload = jobs.build.steps.find((step) =>
    step.uses?.startsWith("tauri-apps/tauri-action@"),
  );
  assert.equal(
    upload.with.releaseId,
    "${{ needs.draft.outputs.release_id }}",
  );

  const publishingJobs = Object.entries(jobs)
    .filter(([, job]) =>
      job.steps?.some((step) => step.run?.includes("draft=false")),
    )
    .map(([name]) => name);
  assert.deepEqual(publishingJobs, ["publish"]);
  for (const job of Object.values(jobs)) assert.equal(job.if, undefined);
});

test("publishing does not require workflow write permission", () => {
  const { jobs } = parseYaml(readFileSync(releaseWorkflowPath, "utf8"));
  const steps = jobs.publish.steps;
  const publish = steps.findIndex((step) => step.name === "Publish release");
  const verifyTag = steps.findIndex(
    (step) => step.name === "Verify tag still points to the built commit",
  );

  assert.equal(
    steps[publish].env.DEFAULT_BRANCH,
    "${{ github.event.repository.default_branch }}",
  );
  assert.match(steps[publish].run, /-f target_commitish="\$DEFAULT_BRANCH"/);
  // 不传提交 SHA 的前提是标签已存在且指向构建的提交。
  assert.ok(verifyTag >= 0 && verifyTag < publish);
});

test("CI skips the release commit on branches but not on tags", () => {
  const { jobs } = parseYaml(readFileSync(ciWorkflowPath, "utf8"));
  const releaseScript = readFileSync(
    join(rootDir, "scripts", "release.mjs"),
    "utf8",
  );

  // 跳过条件依赖发布脚本的提交信息前缀，两处必须一致。
  assert.ok(releaseScript.includes('"commit", "-m", `发布：${tag}`'));
  for (const job of Object.values(jobs)) {
    assert.equal(
      job.if,
      "github.ref_type == 'tag' || !startsWith(github.event.head_commit.message, '发布：v')",
    );
  }
});

test("CI runs cargo test even when clippy fails", () => {
  const { jobs } = parseYaml(readFileSync(ciWorkflowPath, "utf8"));
  const cargoTest = jobs.rust.steps.find((step) => step.name === "cargo test");
  assert.match(cargoTest.if, /!cancelled\(\)/);
});
