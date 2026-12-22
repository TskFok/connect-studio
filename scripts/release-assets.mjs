#!/usr/bin/env node
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

/** 公开 Release 前必须齐全的安装包，文件名由 tauri-action 生成。 */
export function expectedReleaseAssets(version) {
  return [
    `Connect.Studio_${version}_aarch64.dmg`,
    `Connect.Studio_${version}_x64.dmg`,
    "Connect.Studio_aarch64.app.tar.gz",
    "Connect.Studio_x64.app.tar.gz",
    `Connect.Studio_${version}_amd64.AppImage`,
    `Connect.Studio_${version}_amd64.deb`,
    `Connect.Studio-${version}-1.x86_64.rpm`,
    `Connect.Studio_${version}_x64-setup.exe`,
    `Connect.Studio_${version}_x64_en-US.msi`,
  ];
}

export function findMissingAssets(version, names) {
  const uploaded = new Set(names);
  return expectedReleaseAssets(version).filter((name) => !uploaded.has(name));
}

if (
  process.argv[1] &&
  path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  const tag = process.argv[2];
  if (!tag) {
    console.error("用法：node scripts/release-assets.mjs vX.Y.Z < assets.txt");
    process.exit(1);
  }
  const names = readFileSync(0, "utf8").split(/\r?\n/).filter(Boolean);
  const missing = findMissingAssets(tag.replace(/^v/, ""), names);
  if (missing.length > 0) {
    console.error(`${tag} 缺少安装包，保持 Draft：\n${missing.join("\n")}`);
    process.exit(1);
  }
  console.log(`${tag} 安装包齐全。`);
}
