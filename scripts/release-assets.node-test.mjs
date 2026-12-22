import assert from "node:assert/strict";
import { test } from "node:test";
import { expectedReleaseAssets, findMissingAssets } from "./release-assets.mjs";

test("安装包齐全时允许公开，额外附件不影响结果", () => {
  const names = [...expectedReleaseAssets("0.1.3"), "extra.txt"];
  assert.deepEqual(findMissingAssets("0.1.3", names), []);
});

test("列出缺少的安装包", () => {
  const names = expectedReleaseAssets("0.1.3").filter(
    (name) => !name.endsWith(".msi"),
  );
  assert.deepEqual(findMissingAssets("0.1.3", names), [
    "Connect.Studio_0.1.3_x64_en-US.msi",
  ]);
});

test("其他版本的安装包不能代替当前版本", () => {
  const missing = findMissingAssets("0.1.4", expectedReleaseAssets("0.1.3"));
  assert.ok(missing.includes("Connect.Studio_0.1.4_aarch64.dmg"));
});
