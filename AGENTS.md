# Agent 指南

## 方案评估标准

在实施用户指定的方案或候选方案前，逐项评估该方案是否满足以下要求：

- **有效性**：方案能否在负责相关行为的模块中解决已确认的问题？
- **复杂度的合理性**：方案在正确性或清晰度上的提升，是否值得承担由此增加的全部长期复杂度？
- **语义一致性**：方案是否保留了领域概念之间的区别，遵守既有契约，并符合相关代码的原有意图？
- **可验证性**：能否通过针对性测试、契约测试、类型检查、静态分析、已有测试覆盖或有记录的人工检查来验证结果？

## 提交信息规范

采用 [Conventional Commits](https://www.conventionalcommits.org/)：英文 type 开头，中文描述，简短明确。

```
<type>: <中文描述>
```

| type | 用途 |
|------|------|
| `feat` | 新功能 |
| `fix` | 修 bug |
| `refactor` | 重构 |
| `chore` | 日常维护 |
| `ci` | GitHub Actions / 部署配置 |
| `build` | 依赖 / 构建变更 |
| `docs` | 文档 |
| `test` | 测试 |

### 示例

```
feat: 支持连接分组拖拽排序
fix: 修复 SSH 隧道连接超时未提示
refactor: 抽取统一凭据金库派生逻辑
ci: 增加 release 工作流多平台矩阵
docs: 补充发布流程说明
```

### 版本发布提交

`npm run release` 自动生成的版本提交使用固定格式，不参与 changelog 分组：

```
发布：vX.Y.Z
```

## Release Notes

已配置 [Release Drafter](https://github.com/release-drafter/release-drafter)（`.github/release-drafter.yml`）：

- **master/main push**：更新 Draft Release
- **PR 打开/更新**：按标题前缀自动打 label（`feat:`、`fix:` 等）
- **tag 发布**（`release.yml`）：CI 通过后，Tauri 将安装包上传到 Draft；安装包齐全后才公开为正式 Release

按 type 分组：

- **Features** ← `feat`
- **Bug Fixes** ← `fix`
- **Refactors** ← `refactor`
- **Documentation** ← `docs`
- **Tests** ← `test`
- **Build System** ← `build`
- **Continuous Integration** ← `ci`
- **Miscellaneous** ← `chore`

PR 标题需符合提交规范，以便 autolabeler 正确分类。可给 PR 加 `skip-changelog` label 排除出 Release Notes。
