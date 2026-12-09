# Connect Studio

**Connect Studio** 是一款基于 **Tauri 2 + Vite + TypeScript** 构建的跨平台桌面客户端，将开发者日常高频使用的 **终端（SSH）**、**数据（DB / Redis / ES）** 与 **接口（API）** 三大工作台整合在同一套轻量界面中。

> 当前版本（`v0.1.0`）已完成三大工作台的交互界面与 Tauri Rust ↔ TypeScript IPC 基础桥接，后续将逐步接入真实的 SSH、数据库连接及 HTTP 请求执行能力。

## 功能特性

- **终端工作台（Terminal）**
  - 按 `prod` / `staging` / `dev` 环境分组管理主机，支持关键词搜索与「仅看在线」筛选
  - 支持多标签页会话视图与主机新建弹窗
  - 支持基于已有 SSH 主机一键派生隧道数据连接
- **数据工作台（Data）**
  - 统一管理 MySQL、PostgreSQL、Redis、Elasticsearch 数据源
  - 支持列表 / 卡片双视图切换，按环境、协议、状态（在线 / 隧道 / 本地 / 异常）筛选及排序
  - 支持直连与 SSH 隧道连接配置、SQL / 命令聚焦编辑、结果集详情检查器（Inspector）以及快捷命令面板
- **接口工作台（API）**
  - 支持 **HTTP**（GET / POST / PUT / PATCH / DELETE / HEAD / OPTIONS）、**WebSocket**、**SSE** 三协议真实请求与流式调试
  - 支持 URL ↔ Query Params 双向同步、Headers / Params / Body（`form-data` 多文件、`x-www-form-urlencoded`、`raw` JSON/Text/XML、`binary`）编辑与启停
  - 支持 cURL 一键复制与 **cURL 导入解析**、HTTP 同源安全重定向策略及可选「忽略 TLS 证书校验」开关
  - 支持响应体 JSON 结构化树、HTML 沙箱预览/源码切换、文本搜索与复制、脱敏报错收集与错误日志视图
  - 支持本地 SQLite（`connect-studio.db`）持久化：项目 → 模块 → 接口树管理（搜索、展开记忆、复制/移动、拖拽排序）、多环境 Base URL / Headers / `{{变量}}` 合并、历史记录（最近 100 条）与收藏
  - 支持 `.apix-project.json` 导入导出、OpenAPI 3.x / Swagger 2.0（JSON/YAML）导入与脱敏离线 HTML 接口文档导出
  - 支持请求区与响应区「上下堆叠 / 左右并列」一键切换、侧栏与分隔条拖拽持久化
- **交互与效率**
  - 浅色 / 深色主题一键切换
  - 数据工作台与接口工作台分屏比例支持鼠标拖拽并自动持久化
  - 内置全局键盘快捷键，减少鼠标切换成本

## 快捷键

| 快捷键 | 功能 |
| --- | --- |
| `1` / `2` / `3` | 快速切换「终端 / 数据 / 接口」工作台（非输入态） |
| `Cmd/Ctrl + B` | 折叠 / 展开当前工作台侧边栏 |
| `Cmd/Ctrl + K` | 打开数据连接快捷命令面板 |
| `Cmd/Ctrl + I` | 打开 / 关闭结果集检查器（Inspector） |
| `Cmd/Ctrl + Enter` | 在聚焦查询视图中执行当前查询 |
| `Esc` | 关闭当前弹窗、检查器或命令面板 |

## 技术栈

- **前端**：TypeScript 5、Vite 6、原生 DOM + CSS 变量主题体系
- **桌面端 / 后端**：Tauri 2、Rust (Edition 2021)、Serde

## 目录结构

```text
connect-studio/
├── index.html                 # 前端入口 HTML
├── package.json               # 前端脚本与依赖配置
├── tsconfig.json              # TypeScript 编译配置
├── vite.config.ts             # Vite 开发与构建配置（默认端口 1420）
├── src/
│   ├── main.ts                # 应用启动、工作台切换、快捷键与 URL 调试参数
│   ├── types/index.ts         # 公共类型定义
│   ├── data/mock.ts           # 工作台原型 Mock 数据
│   ├── services/backend.ts    # Tauri IPC 调用封装
│   ├── styles/main.css        # 全局样式与浅/深色主题变量
│   ├── utils/                 # DOM 工具与分屏拖拽逻辑
│   └── views/                 # 模板及三大工作台视图逻辑（terminal / data / api）
└── src-tauri/
    ├── Cargo.toml             # Rust 依赖配置
    ├── tauri.conf.json        # Tauri 应用窗口与打包配置
    ├── capabilities/          # Tauri 2 权限配置
    ├── icons/                 # 多平台应用图标
    └── src/                   # Rust 入口与 Tauri Commands
```

## 快速开始

### 环境要求

- [Node.js](https://nodejs.org/) 18+（含 npm）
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

## 后续规划

- [ ] 接入真实 SSH 终端会话与端口转发隧道（Rust 后端）
- [ ] 接入 MySQL / PostgreSQL / Redis / Elasticsearch 真实连接与查询执行
- [x] 接入 HTTP / WebSocket / SSE 接口请求发送、项目管理、多环境变量、导入导出与 SQLite 持久化
- [ ] 终端与数据连接本地加密持久化与导入导出
