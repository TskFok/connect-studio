import type { WorkspaceId } from "../types";
import { $req } from "../utils/dom";
import { getAppVersion } from "../workspaces/db/appVersion";
import { createOpenLogDirectory } from "./openLogDirectory";

interface FeatureSection {
  title: string;
  items: readonly string[];
}

export interface FeatureTopic {
  id: WorkspaceId | "common";
  label: string;
  summary: string;
  sections: readonly FeatureSection[];
}

/** 各工作台功能的精简介绍，内容与 README「功能特性」保持一致。 */
export const FEATURE_TOPICS: readonly FeatureTopic[] = [
  {
    id: "term",
    label: "终端",
    summary: "管理 SSH 主机，在多标签终端中操作服务器并传输文件。",
    sections: [
      {
        title: "主机管理",
        items: [
          "SSH 主机与彩色分组，支持搜索、标星和拖拽排序",
          "密码、私钥、私钥加口令认证，以及 2FA / 堡垒机交互认证",
          "连接测试、Keepalive 配置与主机指纹核验",
        ],
      },
      {
        title: "终端会话",
        items: [
          "多标签会话，断线后按回车重连",
          "字体、光标、历史行数与 UTF-8 / GBK / Big5 等字符集设置",
          "多套配色，可从动态壁纸自动取色",
          "实时诊断日志采集与导出",
        ],
      },
      {
        title: "文件传输",
        items: [
          "本地与远程双栏浏览，多选后并发上传、下载",
          "实时进度、取消、覆盖策略与传输历史",
          "在终端会话内快速上传、下载文件",
        ],
      },
    ],
  },
  {
    id: "db",
    label: "数据库",
    summary: "支持 MySQL / MariaDB、PostgreSQL、SQLite、SQL Server 与 ClickHouse。",
    sections: [
      {
        title: "连接管理",
        items: [
          "连接分组与拖拽排序、TLS/SSL、只读连接",
          "SSH 隧道可直接复用终端工作台的主机，也可手动配置",
          "空闲超时断开，休眠或断网后自动探测恢复",
        ],
      },
      {
        title: "对象与数据",
        items: [
          "浏览和收藏表，管理结构、索引、触发器、外键与例程",
          "分页、排序、多条件筛选，单元格编辑后批量提交",
          "导入、导出 .sql，导出 Excel，复制 INSERT / JSON",
          "外键关系图与结构变更 SQL 预览",
        ],
      },
      {
        title: "SQL 编辑器",
        items: [
          "多标签编辑、上下文补全、格式化与常用片段收藏",
          "多语句执行、取消查询、EXPLAIN / EXPLAIN ANALYZE",
          "高危语句执行前二次确认",
        ],
      },
      {
        title: "对比与数据任务",
        items: [
          "跨连接对比表和字段结构，导出 Excel 或同步结构",
          "跨连接数据同步（合并 / 镜像）与数据传输（追加 / 替换）",
          "执行前预览，后台运行并显示进度，可安全取消",
        ],
      },
    ],
  },
  {
    id: "redis",
    label: "Redis",
    summary: "支持 Standalone、Sentinel 与 Cluster 三种拓扑。",
    sections: [
      {
        title: "连接管理",
        items: [
          "TLS、自定义 CA 与双向 mTLS，支持连接标签",
          "SSH 隧道直接复用终端工作台的主机",
        ],
      },
      {
        title: "Key 浏览与编辑",
        items: [
          "按分隔符展示键树，支持筛选、自动刷新与批量删除",
          "读写 String、Hash、List、Set、ZSet、Stream、JSON、Array 与 VectorSet",
          "JSON、Hex、Base64、Gzip、MessagePack、Protobuf 等多格式解码",
        ],
      },
      {
        title: "查询工具",
        items: [
          "RediSearch 索引管理、可视化查询、向量 KNN 与聚合查询",
          "Workbench 批处理、命令补全、历史与 TimeSeries / Geo 图表",
          "独立 CLI 会话与可导入导出的查询库",
        ],
      },
      {
        title: "运维观测",
        items: [
          "实例概览趋势、键空间分析与 Cluster 槽位拓扑",
          "Slow Log、Pub/Sub 与 Profiler 实时观测",
        ],
      },
    ],
  },
  {
    id: "es",
    label: "Elasticsearch",
    summary: "在 Dev Tools 风格的控制台中调试请求，并管理索引与集群。",
    sections: [
      {
        title: "连接管理",
        items: [
          "Basic、API Key 与 Bearer Token 认证，多种 TLS 校验策略",
          "环境标识与只读保护，SSH 通道复用终端工作台的主机",
        ],
      },
      {
        title: "控制台",
        items: [
          "语法高亮、智能补全、实时诊断与常用模板",
          "危险写删确认，超大响应支持预览与全量读取",
          "保存请求、拖拽排序、标签筛选与加密导入导出",
        ],
      },
      {
        title: "集群管理",
        items: [
          "索引、Settings、Mapping、Alias 与模板管理",
          "Rollover、Reindex、Shrink、Split 与 Force Merge",
          "Ingest Pipeline 模拟、Analyzer 与 Runtime Fields 工具",
          "集群概览、运维指标与索引列表",
        ],
      },
      {
        title: "AI 辅助",
        items: [
          "可选接入 OpenAI、DeepSeek、Kimi 或 Ollama 兼容服务",
          "分析响应结果，用自然语言生成请求",
          "AI 分析失败时自动改用本地规则",
        ],
      },
    ],
  },
  {
    id: "api",
    label: "接口",
    summary: "调试 HTTP、WebSocket 与 SSE，并按项目管理接口。",
    sections: [
      {
        title: "请求调试",
        items: [
          "编辑 Params、Headers 与多种 Body，URL 和参数双向同步",
          "随时取消 HTTP 请求，WebSocket / SSE 空闲超时可配置",
          "JSON 树、HTML 预览、响应搜索与错误日志",
        ],
      },
      {
        title: "项目管理",
        items: [
          "项目、模块、接口树，支持搜索、复制、移动与拖拽排序",
          "多环境变量、请求历史与收藏",
          "请求参数、请求头与响应内容在本机加密保存",
        ],
      },
      {
        title: "导入与导出",
        items: [
          "导入、复制 cURL",
          "导入 OpenAPI 3.x / Swagger 2.0",
          "导出脱敏的离线 HTML 接口文档",
        ],
      },
    ],
  },
  {
    id: "common",
    label: "通用",
    summary: "五个工作台共用的搜索、备份、安全与界面能力。",
    sections: [
      {
        title: "搜索与界面",
        items: [
          "全局搜索并打开数据库、Redis、Elasticsearch 连接",
          "浅色 / 深色主题，连接管理页支持卡片 / 列表视图",
        ],
      },
      {
        title: "备份与安全",
        items: [
          "整体导入 / 导出五个工作台的配置，备份文件加密并受密码保护",
          "导入时可选择合并或覆盖替换",
          "连接凭据加密保存，主密钥存放在系统钥匙串中",
        ],
      },
    ],
  },
];

function shortcutRows(isMac: boolean): readonly (readonly [string, string])[] {
  const mod = isMac ? "⌘" : "Ctrl";
  return [
    ["1 – 5", "切换工作台"],
    [`${mod} B`, "折叠 / 展开侧边栏"],
    [`${mod} K`, "打开全局搜索或当前工作台的命令面板"],
    [`${mod} Enter`, "执行 SQL、命令或发送请求"],
    [`${mod} F`, "搜索数据库表或接口响应"],
    [`${mod} + / - / 0`, "调整终端字号"],
    ["Esc", "关闭当前弹窗"],
  ];
}

function createElement<K extends keyof HTMLElementTagNameMap>(
  tag: K, className = "", text = "",
): HTMLElementTagNameMap[K] {
  const element = document.createElement(tag);
  if (className) element.className = className;
  if (text) element.textContent = text;
  return element;
}

function createSection(title: string, body: HTMLElement): HTMLElement {
  const section = createElement("section", "intro-section");
  section.append(createElement("h3", "", title), body);
  return section;
}

function createTopicContent(topic: FeatureTopic, isMac: boolean): HTMLElement[] {
  const sections = topic.sections.map(({ title, items }) => {
    const list = createElement("ul");
    list.append(...items.map((item) => createElement("li", "", item)));
    return createSection(title, list);
  });
  if (topic.id === "common") {
    const list = createElement("dl", "intro-shortcuts");
    for (const [keys, description] of shortcutRows(isMac)) {
      const term = createElement("dt");
      term.append(createElement("kbd", "kbd", keys));
      list.append(term, createElement("dd", "", description));
    }
    sections.push(createSection("常用快捷键", list));
    const logs = createElement("div", "intro-logs");
    logs.append(
      createElement("p", "", "应用异常退出或启动失败时，可查看本机日志。已知格式的凭据会自动隐去，但仍可能包含主机名、用户名和路径，发送给他人前请先检查。"),
      createOpenLogDirectory(),
    );
    sections.push(createSection("运行日志", logs));
  }
  return [createElement("p", "intro-summary", topic.summary), ...sections];
}

export function initFeatureIntro({ isMac }: { isMac: boolean }) {
  const button = $req<HTMLButtonElement>("#introBtn");
  const dialog = $req<HTMLDialogElement>("#introDialog");
  const tabList = $req("#introTabs");
  const panel = $req("#introPanel");

  $req("#introVersion").textContent = `v${getAppVersion()}`;

  const tabs = FEATURE_TOPICS.map((topic) => {
    const tab = createElement("button");
    tab.type = "button";
    tab.id = `introTab-${topic.id}`;
    tab.setAttribute("role", "tab");
    tab.setAttribute("aria-controls", panel.id);
    if (topic.id !== "common") {
      tab.dataset.ws = topic.id;
      const dot = createElement("span", "dot ws-dot");
      dot.setAttribute("aria-hidden", "true");
      tab.append(dot);
    }
    tab.append(topic.label);
    return tab;
  });
  tabList.append(...tabs);

  const select = (index: number) => {
    tabs.forEach((tab, i) => {
      tab.setAttribute("aria-selected", String(i === index));
      tab.tabIndex = i === index ? 0 : -1;
    });
    panel.setAttribute("aria-labelledby", tabs[index].id);
    panel.replaceChildren(...createTopicContent(FEATURE_TOPICS[index], isMac));
    panel.scrollTop = 0;
  };

  tabs.forEach((tab, index) => {
    tab.addEventListener("click", () => select(index));
    tab.addEventListener("keydown", (event) => {
      if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
      event.preventDefault();
      const step = event.key === "ArrowRight" ? 1 : -1;
      const next = (index + step + tabs.length) % tabs.length;
      select(next);
      tabs[next].focus();
    });
  });

  const close = () => dialog.close();
  button.addEventListener("click", () => {
    if (dialog.open) return;
    select(0);
    dialog.showModal();
    tabs[0].focus();
  });
  $req("#introClose").addEventListener("click", close);
  dialog.addEventListener("close", () => button.focus());

  return { isOpen: () => dialog.open, close };
}
