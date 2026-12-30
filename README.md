# Connect Studio

**Connect Studio** 是一款基于 **Tauri 2 + React 19 + Vite + TypeScript** 构建的跨平台桌面客户端，将开发者日常高频使用的 **终端（SSH）**、**数据库（MySQL / PostgreSQL / SQLite / SQL Server / ClickHouse）**、**Redis**、**Elasticsearch** 与 **接口（API）** 五大工作台整合在同一套轻量界面中，并通过统一系统钥匙串主密钥（HKDF-SHA256 域隔离派生）保护各工作台敏感凭据。

> 当前版本（`v1.0.1`）五大工作台已全部完成生产级原生 Rust 后端与 React 工作区落地。

## 功能特性

- **终端工作台（Terminal）**
  - **连接与分组管理**：新建 / 编辑 / 删除 SSH 主机与自定义颜色分组、搜索、重点标星、组内与分组拖拽排序、连接测试、密码 / 私钥 / 私钥+口令认证、Keepalive 配置
  - **多标签 xterm.js 终端**：支持多标签会话（`Shift+单击` 关闭）、Rust 后端输出流控与有序输入队列、`keyboard-interactive` 动态交互认证弹窗（2FA / 堡垒机）、断线回车快速重连、字体缩放（`Cmd/Ctrl + +/-/0`）与终端内快速 SFTP 上传/下载
  - **双栏文件传输工作区**：多连接标签常驻保活、本地/远程双栏虚拟列表浏览、搜索、多选队列并发上传下载、实时进度与取消、覆盖策略弹窗、断线快速重连与传输历史持久化
  - **终端设置与诊断日志**：字体/光标/历史行数（1,000～500,000 行）/多字符集（UTF-8/GBK/GB2312/GB18030/Big5）、全套 Symphony 配色与动态壁纸 Matugen 自动取色预览，以及实时诊断日志采集与导出
  - **SSH 主机复用**：数据库、Redis、Elasticsearch 的 SSH 隧道复用终端主机时，支持密码、密钥（含带口令的私钥）和「密钥 + 密码」两步认证。私钥口令只在本机解密私钥，不会发送给服务器；私钥路径须为绝对路径或以 `~/` 开头。主机缺少凭据、私钥不可用或已被删除时，会提示具体原因
  - **安全存储与信任**：独立 `terminal.db` + 统一系统钥匙串主密钥 AES-256-GCM 凭据加密 + 独立应用级 `known_hosts` 主机指纹核验与单主机缓存清除
  - **主机信任规则**：
    - 复用终端主机时，终端、数据库、Redis、Elasticsearch 共用应用数据目录中的 `known_hosts`，对同一把密钥的判断一致。在终端清除或撤销密钥后，其他工作台下次连接也不再放行。各工作台中手动填写的 SSH 主机使用各自的信任记录，与终端互不影响
    - 首次连接未知主机时，终端、Redis、Elasticsearch 会要求核对指纹。**数据库不弹窗，会自动信任并记录密钥**；如果是终端主机，密钥写入共用的 `known_hosts`，之后其他工作台也不再询问。需要核对指纹的主机，请先在终端连接一次
    - 密钥与记录不符、密钥已撤销，或 `known_hosts` 中有格式错误的行时，所有工作台都会在发送凭据前拒绝连接。格式错误会提示行号，修正或删除该行后即可重试
    - Redis 中手动填写的主机如果以前只在终端确认过指纹，升级后需要在 Redis 中重新确认一次
- **数据库工作台（Database）**
  - **五大引擎与连接管理**：原生支持 **MySQL / MariaDB**、**PostgreSQL**、**SQLite**、**SQL Server**、**ClickHouse**；支持连接分组与拖拽排序、TLS/SSL（CA PEM / PKCS#12 / 主机名覆盖）、空闲超时断开与休眠/断网恢复探测、只读连接与服务端只读感知；**SSH 隧道支持直接复用「终端」工作台已维护的 SSH 主机**（并保留手动 SSH 配置兼容）
  - **已保存的密码**：数据库、SSH 和 PKCS#12 密码只由后端读取。编辑连接时只提示「已保存」，不显示原文，「显示密码」也只能查看本次新输入的内容
    - 留空表示保持不变，输入新内容表示替换，勾选「清空已保存的…密码」表示清空。三项密码互不影响，「测试连接」与「保存」按同样的规则处理
    - 修改主机或端口后，未改动的密码会继续沿用，并在连接时发给新地址。新地址不应使用原密码时，请替换或清空
    - 已打开的连接只改密码也需要重新连接，点击「保存并连接」即可。连接失败时，原连接继续可用
    - 选择复用终端主机后，保存时会清空原来手动填写的 SSH 密码；关闭 SSL 或 SSH、移除 PKCS#12 路径时，对应密码也一并清空
  - **对象浏览、表数据与结构管理**：虚拟滚动对象树与表收藏、数据库/Schema 概览（搜索、新建表、修改/重命名库、例程/事件、带进度的 `.sql` 导入与导出）；多标签表内容页（数据/结构/索引/触发器/外键/创建表/SQL），支持虚拟滚动分页/排序/多条件 Where 筛选、列宽/隐藏偏好持久化、大字段按需加载、单元格行内编辑批量提交与删除、复制 INSERT/JSON、独立 Web Worker 原始二进制流式导出 Excel、外键关系图（可复制 Mermaid 源码）与结构变更 SQL 预览
  - **Monaco SQL 编辑器**：多 SQL 标签独立状态、上下文感知 SQL 自动补全、SQL 格式化、多语句执行与取消查询、EXPLAIN / EXPLAIN ANALYZE、高危语句二次确认与常用 SQL 片段收藏
  - **数据库对比、结构同步与数据任务**：跨连接数据库表/字段结构对比（支持导出 3 表 Excel）与带 SHA-256 计划指纹漂移校验的结构同步；跨连接/跨类型事务安全数据同步（合并/镜像）与数据传输（追加/替换），支持预览冻结加密快照、后台执行进度推送、安全取消与退出拦截保护
- **Redis 工作台（Redis）**
  - **连接与安全传输**：支持 Standalone / Sentinel / Cluster 三种拓扑、TLS / 自定义 CA PEM / 双向 mTLS，SSH 隧道直接复用「终端」工作台已维护的 SSH 主机及其主机密钥信任记录；支持连接标签与独立 `app_data_dir/redis/` AES-256-GCM 凭据金库
  - **全二进制安全 Key Browser 与多格式解码**：支持任意字节键名与集合元素、可配置分隔符键树与虚拟滚动、定时自动刷新、DB 0–15 切换、String 多格式编解码（UTF-8/ASCII/Hex/Binary/Base64/JSON + Gzip/Zlib/Deflate + 隔离 Worker 只读解码 MessagePack/PHP Serialized/无 Schema Protobuf）、Hash/List/Set/ZSet/Stream（含 Consumer Groups & Pending/XCLAIM）/RedisJSON 树/Array/VectorSet 深度读写及后台并发批量删除
  - **RediSearch / Workbench / CLI / 拓扑与运维观测**：RediSearch 索引管理、可视化查询构建、向量 KNN 与 FT.AGGREGATE 聚合查询；Workbench 批处理/命令补全/TimeSeries & Geo 可视化图表与命令历史；独立持久 CLI 会话；Cluster 槽位拓扑；实例概览趋势与可取消后台键空间分析；Slow Log / PubSub / Profiler 实时观测、Query Library 查询包导入导出与 `Ctrl/Cmd+K` 快捷操作面板
- **Elasticsearch 工作台（Elasticsearch）**
  - 多连接管理（Basic / API Key / Bearer Token 认证、4 种 TLS 校验策略、环境与只读保护、系统钥匙串统一凭据金库）
  - **已保存的凭据**：Elasticsearch 密码、API Key、Bearer Token、SSH 密码、私钥口令和 AI 的 API Key 只由后端读取，编辑时只提示「已保存」，不显示原文
    - 与数据库连接相同：留空表示保持不变，输入新内容表示替换，勾选「清空已保存的…」表示清空。更换认证方式后需要输入新方式的凭据
    - 清空凭据的连接仍可使用，请求不携带认证信息
    - AI 的 API Key 只发给保存时的服务地址。更换服务地址后需要重新输入
  - **只读连接与请求地址**：后端按实际发出的请求判断是否会修改数据，只读连接的写请求在发送前被拒绝。请求只能发往已保存的连接地址，也不跟随重定向
  - **降级到旧版本**：连接改由应用数据目录中的 `es/connections.json` 保存，同时在旧位置保留一份副本，v1.0.1 仍可读取。降级期间修改的连接会在升级后合并，以较新的一份为准；期间删除的连接可能重新出现，但不含凭据
  - **SSH 通道直接复用「终端」工作台 SSH 主机**：凭证由 Rust 后端直接从 `terminal.db` 解密并共享 `known_hosts` 主机密钥信任库，支持首次指纹核验与一键信任
  - 基于 **Monaco Editor** 的 Kibana Dev Tools 风格 Console：自定义 `es-console` 语法高亮、浅/深双主题、智能补全与实时诊断、常用模板、危险写删确认与 `_search` 大 `size` 预警、超大响应预览/全量双读
  - 按连接隔离的请求管理（虚拟滚动、拖拽排序、标签筛选与多选批量编辑标签、明文/AES-GCM 加密导入导出、600ms 防抖草稿与冷热双分区持久化）
  - **集群运维治理（Admin）**：索引创建、打开、关闭与删除、Settings/Mapping 管理与 Mapping Diff、Alias 切换、Rollover/Reindex/Shrink/Split/Force Merge、模板与 Ingest Pipeline 管理及 Simulate、Analyzer 与 Runtime Fields 工具
  - **服务器状态（Status）**：概览、运维指标与索引列表三标签按需懒加载与 30 秒缓存
  - **AI 辅助与错误诊断**：可选 OpenAI/DeepSeek/Kimi/Ollama 兼容配置、Rust 原生流式背压 AI 分析（失败自动回退本地规则分析）与自然语言生成、开关式脱敏错误日志诊断
- **接口工作台（API）**
  - 支持 **HTTP**（GET / POST / PUT / PATCH / DELETE / HEAD / OPTIONS）、**WebSocket**、**SSE** 三协议真实请求与流式调试
  - 支持 URL ↔ Query Params 双向同步、Headers / Params / Body（`form-data` 多文件、`x-www-form-urlencoded`、`raw` JSON/Text/XML、`binary`）编辑与启停
  - 支持 cURL 一键复制与 **cURL 导入解析**、HTTP 同源安全重定向策略及可选「忽略 TLS 证书校验」开关
  - HTTP 请求可随时取消，Rust 后端按请求 ID 中止对应操作，默认总超时为 30 秒。WebSocket 和 SSE 共用可配置的空闲超时，默认 5 分钟
  - 支持响应体 JSON 结构化树、HTML 沙箱预览/源码切换、文本搜索与复制、脱敏报错收集与错误日志视图
  - 本地 SQLite（`connect-studio.db`）保存项目、模块、接口、多环境配置、历史和收藏。项目树支持搜索、展开记忆、复制、移动和拖拽排序。HTTP、WebSocket、SSE 各保留最近 100 条历史，侧栏按当前协议显示
  - Rust 端的 `ApiVault` 从系统钥匙串统一主密钥派生独立密钥，用 AES-256-GCM 加密项目全局配置、请求头、参数、请求体、响应头和响应体。首次打开旧库时自动迁移这些字段。名称、URL 和备注仍以明文保存
  - 支持 OpenAPI 3.x / Swagger 2.0（JSON/YAML）导入与脱敏离线 HTML 接口文档导出
  - 支持请求区与响应区「上下堆叠 / 左右并列」一键切换、侧栏与分隔条拖拽持久化
- **交互与效率**
  - 浅色 / 深色主题一键切换
  - 终端、数据库、Redis、Elasticsearch 连接管理页支持卡片 / 列表双视图、搜索与条件筛选
  - 顶部标题栏提供全局搜索，可跨数据库、Redis、Elasticsearch 查找并打开已保存连接
  - Elasticsearch 控制台与接口工作台的分屏比例支持鼠标拖拽并自动持久化
  - 内置全局键盘快捷键，减少鼠标切换成本

## macOS 本地网络权限

Connect Studio 启动时会尝试触发系统的本地网络授权提示。启动检查不会发送数据，也不会登录已保存的服务器。需要连接局域网内的 SSH 主机、数据库或其他服务时，请选择「允许」。

macOS 会记住你的选择。如果之前拒绝了访问，可在「系统设置 → 隐私与安全性 → 本地网络」中打开 Connect Studio 的开关，再重试连接。

## 运行日志

应用把运行日志、启动失败原因和崩溃（Rust panic）信息写入本机文件，不会上传。可从停用工作台的提示页，或顶部「功能介绍 → 通用 → 运行日志」点击 **打开日志目录**。

| 平台 | 位置 |
| --- | --- |
| macOS | `~/Library/Logs/com.connectstudio.desktop/` |
| Windows | `%LOCALAPPDATA%\com.connectstudio.desktop\logs\` |
| Linux | `~/.local/share/com.connectstudio.desktop/logs/`（设置了 `XDG_DATA_HOME` 时以其为准） |

- **保留策略**：当前日志为 `connect-studio.log`，单个文件达到 2 MiB 后滚动为 `connect-studio.1.log`，最多保留 5 个文件，合计不超过 10 MiB。macOS 和 Linux 上仅当前用户可读写。
- **脱敏**：写入前会清除 URL 中的用户信息和查询参数、认证与 Cookie 请求头、`password` / `token` / `api key` / `secret` 等键值，以及 PEM 私钥。脱敏按已知格式识别，**不能保证清除所有敏感信息**；日志仍可能包含主机名、用户名和本机路径，发送给他人前请先检查。
- **局限**：正式版不附带调试信息，崩溃记录中的调用栈通常没有源码行号，Windows 上可能只有地址，应以错误消息和位置为准。系统强制结束、内存访问错误等非 panic 的崩溃不会留下记录。终端「诊断日志」页的内容只保存在内存中；界面脚本错误目前也不会写入日志文件。

## 整体备份

点击顶部标题栏右侧、主题按钮左边的 **整体导入 / 导出** 按钮。整体备份将终端和数据库的连接与分组、Redis 连接与标签、Elasticsearch 连接、SSH 通道与保存请求，以及接口项目、环境配置、最近响应和收藏写入一个 JSON 文件。连接凭据和跨工作台的 SSH 引用随备份保存。备份使用 Argon2id 和 AES-256-GCM 加密，恢复时需要导出密码。

- **合并导入（默认）**保留五个工作台的现有配置，追加备份中的记录，并自动更新导入记录之间的 SSH 引用。
- **覆盖替换**在密码与备份内容通过校验后清除上述现有配置，再还原备份。提交前需要勾选确认。

导入完成后，已打开的工作台自动刷新，尚未打开的在首次打开时读取新数据；顶栏数量和全局搜索随即更新。接口请求历史仅保存在本机，不随备份迁移。跨设备恢复项目请使用整体加密备份，导入外部接口定义请使用 OpenAPI / Swagger。

## 快捷键

| 快捷键 | 功能 |
| --- | --- |
| `1` / `2` / `3` / `4` / `5` | 依次切换终端、数据库、Redis、Elasticsearch、接口。输入框、终端会话或 Monaco 编辑器聚焦时及弹窗打开时不触发 |
| `Cmd/Ctrl + B` | 折叠 / 展开当前工作台侧边栏。终端工作台在 macOS 仅响应 `Cmd + B`，其他平台在终端聚焦时放行 `Ctrl + B`（可改用 `Ctrl + Shift + B`），以便 tmux 使用 |
| `Cmd/Ctrl + K` | 打开全局搜索，查找数据库、Redis、Elasticsearch 连接。数据库与 Redis 工作台内打开各自的面板。终端聚焦时放行 `Ctrl + K`，Monaco 内保留组合键 |
| `Cmd/Ctrl + Enter` | 在数据库 SQL 编辑器、Redis Workbench 与 Elasticsearch 控制台执行当前内容。在接口工作台发送或取消 HTTP 请求，连接或断开 WebSocket / SSE |
| `Cmd/Ctrl + F` | 在接口工作台打开或关闭响应文本搜索。在数据库工作台搜索表 |
| `Shift + 单击` 行复选框 | 在数据库表数据页批量选中或取消与上次单击行之间的所有行（限当前页） |
| `Cmd/Ctrl + +/-/0` | 在终端会话视图中放大 / 缩小 / 重置字号 |
| `Esc` | 关闭当前弹窗或命令面板（终端会话内放行给 Vim / tmux） |

## 技术栈

- **前端**：TypeScript 5、Vite 8、React 19，应用外壳与五个工作台在同一个 React root 中，各有错误边界，共用 CSS 变量主题体系。启动时只加载当前工作台，其余在首次打开时加载，之后保持挂载，切换不会中断会话或丢失未保存的内容（[启动耗时记录](docs/startup-performance.md)）
- **主要前端依赖**：Monaco Editor、xterm.js、Radix UI（共享组件库）、Tailwind CSS、Zustand、TanStack Query / Virtual
- **桌面端 / 后端**：Tauri 2、Rust (Edition 2021)、Tokio、reqwest、rustls、russh、rusqlite，IPC 类型绑定由 tauri-specta 生成

## 目录结构

```text
connect-studio/
├── index.html                 # 前端入口 HTML
├── package.json               # 前端脚本与依赖配置
├── tsconfig.json              # TypeScript 编译配置
├── vite.config.ts             # Vite 开发、构建与 Vitest 配置（默认端口 1420）
├── docs/plans/                # 各工作台迁移与 UI 收敛方案
├── docs/startup-performance.md # 前端启动耗时的测量方法与结果
├── scripts/                   # 发布脚本、ESLint 规则与依赖安全补丁
├── src/
│   ├── main.tsx               # 应用启动：查询启动失败的工作台，创建并渲染外壳
│   ├── components/            # 跨工作台共用的 UI 组件库（ui）、连接管理、连接编辑与错误边界组件
│   ├── hooks/                 # 共用 Hook（侧边栏拖拽调宽）
│   ├── ipc/bindings.ts        # tauri-specta 生成的 IPC 类型绑定（npm run bindings 更新）
│   ├── lib/                   # 共享组件库的类名工具（cn）
│   ├── services/              # 应用信息与本机文件选择封装
│   ├── styles/                # 全局样式、设计变量与浅/深色主题
│   ├── test/                  # 测试初始化与 Monaco 模拟
│   ├── types/index.ts         # 外壳公共类型定义
│   ├── utils/                 # DOM 工具、日志脱敏、应用版本与 Monaco 运行时
│   ├── views/                 # 外壳组件与状态、工作台注册与按需加载、快捷键、全局搜索与整体备份
│   └── workspaces/            # terminal / db / redis / es / api
└── src-tauri/
    ├── Cargo.toml             # Rust 依赖配置
    ├── tauri.conf.json        # Tauri 应用窗口与打包配置
    ├── Info.plist             # macOS 本地网络权限说明
    ├── capabilities/          # Tauri 2 权限配置
    ├── icons/                 # 多平台应用图标
    ├── src/                   # Rust 入口、Tauri Commands 与各工作台后端
    └── vendor/                # 带本地补丁的 mysql_async / tiberius / deadpool-sqlite
```

## 快速开始

### 环境要求

- [Node.js](https://nodejs.org/) 推荐使用与 CI 一致的 24.x（含 npm）
- [Rust 工具链](https://www.rust-lang.org/tools/install)（`rustc` / `cargo`）
- 对应操作系统的 [Tauri 2 系统构建依赖](https://v2.tauri.app/start/prerequisites/)

### 安装依赖

```bash
npm install
```

### 本地开发

仅启动前端开发服务器（访问 `http://localhost:1420`）：

```bash
npm run dev
```

启动完整 Tauri 桌面客户端（自动联动前端热更新）：

```bash
npm run tauri dev
```

### 构建打包

仅执行类型检查与前端构建：

```bash
npm run build
```

构建桌面端发行安装包：

```bash
npm run tauri build
```

macOS 本地构建与 GitHub Release 共用 `src-tauri/tauri.conf.json` 中的 `bundle.macOS.signingIdentity` 设置。默认值 `"-"` 让 Tauri 在生成 DMG 前自动对应用进行临时签名（ad hoc），无需在安装后手动运行 `codesign`。临时签名不包含 Apple 公证，首次打开下载的应用时，macOS 仍可能要求确认。

### 发布

```bash
# 默认递增 patch，例如 0.1.0 -> 0.1.1
npm run release

# 指定比当前版本更高的稳定版本，例如当前为 0.1.0 时
npm run release -- 0.2.0

# 重新推送当前版本标签（例如提交已推送但标签推送失败时重试）
npm run release -- --current
```

发布前会先检查工作区干净、当前分支与 `origin` 完全同步，并在本地执行 `npm test`、`npm run build`、`cargo test`；通过后同步更新 `package.json`、`package-lock.json`、`src-tauri/tauri.conf.json`、`src-tauri/Cargo.toml`、`src-tauri/Cargo.lock`、`src/utils/appVersion.ts` 与 `README.md` 中的“当前版本”，创建 `发布：vX.Y.Z` 提交并推送分支及附注标签 `vX.Y.Z`。

标签推送后，`release.yml` 依次执行三平台 CI、把各平台安装包上传到 Draft Release，并在安装包齐全后才公开。任一步失败时 Release 保持 Draft：偶发错误可在 GitHub Actions 中重跑失败的任务；需要改代码时，推送修复后执行 `npm run release -- --current`。已公开的版本不能重新发布，请发布新版本。

## 后续规划

- [x] 接入真实 SSH 终端会话、SFTP 文件传输、主机密钥信任与终端加密持久化（Rust 后端）
- [x] 接入 Redis 真实连接（Standalone/Sentinel/Cluster/TLS/复用终端 SSH 主机）、全二进制 Key Browser 与解码 Worker、RediSearch/Workbench/CLI/Cluster 拓扑、数据库分析与 SlowLog/PubSub/Profiler 运维观测
- [x] 接入 Elasticsearch 真实连接、终端 SSH 主机复用隧道、Monaco Console、Admin 运维治理、Status 状态监控、AI 流式辅助与错误诊断
- [x] 接入 MySQL / MariaDB / PostgreSQL / SQLite / SQL Server / ClickHouse 真实连接（含复用终端 SSH 主机隧道）、对象浏览、数据与结构编辑、Monaco SQL 补全、跨连接结构对比同步与数据同步/传输任务
- [x] 接入 HTTP / WebSocket / SSE 接口请求发送、项目管理、多环境变量、导入导出与 SQLite 持久化
