import {
  createMockConns,
  ENVS,
  ERR_TXT,
  PAL,
  PROTO,
  RS_ROWS,
  TY,
  TYPES,
} from "../data/mock";
import type {
  ConnFilterId,
  ConnItem,
  ConnSourceMode,
  ConnTypeId,
  DataViewState,
  ProtoId,
  RunState,
  SortKey,
  ViewMode,
  WorkspaceId,
} from "../types";
import { $, $$, $req, clockNow, toast } from "../utils/dom";

export interface DataController {
  openProto: (proto: ProtoId, name: string, tunnel: boolean) => void;
  openDlg: (src?: ConnSourceMode) => void;
  closeDlg: () => void;
  openPal: () => void;
  closePal: () => void;
  closeInspector: () => void;
  toggleInspector: () => void;
  runQuery: (fail?: boolean) => void;
  setRun: (
    state: RunState,
    opt?: { rows?: number; ms?: number; clock?: string },
  ) => void;
  setFilter: (f: ConnFilterId) => void;
  setViewMode: (v: ViewMode) => void;
  setOpenGroups: (keys: string[]) => void;
  setSelected: (names: string[]) => void;
  setSearch: (kw: string) => void;
  setPinManual: (collapsed: boolean) => void;
  openAdvanced: () => void;
  openInspectorFirstRow: () => void;
}

export function initDataWorkspace(opts: {
  setWs: (ws: WorkspaceId) => void;
}): DataController {
  const conns = createMockConns();

  const state: DataViewState = {
    f: "all",
    q: "",
    sort: "recent",
    view: "list",
    sel: [],
    open: { prod: true },
    full: {},
    pinManual: null,
  };

  let curProto: ProtoId = "db";
  let curName = "orders-db";
  let curTunnel = true;

  const rs = { rows: 128, ms: 12, lat: 9, clock: "15:58:12" };
  let runTimer: ReturnType<typeof setTimeout> | undefined;

  let curT: ConnTypeId = "mysql";
  let curSrc: ConnSourceMode = "ssh";
  let curHost = "bastion";

  const inspEl = $req("#insp");
  const rbodyEl = $req("#rbody");
  const dlgMask = $req("#dlgMask");
  const palMask = $req("#palMask");
  const palInput = $req<HTMLInputElement>("#palInput");
  const palList = $req("#palList");
  const qInput = $req<HTMLInputElement>("#q");
  const groupsEl = $req("#groups");
  const pinnedEl = $req("#pinned");
  const pinChipsEl = $req("#pinChips");

  function statusHTML(c: ConnItem): string {
    if (c.err) {
      return `<span class="lat"><span class="dot" style="background:var(--danger)"></span>${ERR_TXT[c.err]}</span>`;
    }
    return c.on
      ? `<span class="lat"><span class="dot ok"></span>${c.ms} ms</span>`
      : '<span class="lat"><span class="dot off"></span>离线</span>';
  }

  function ago(m: number): string {
    return m < 60
      ? `${m} 分钟前`
      : m < 1440
        ? `${Math.floor(m / 60)} 小时前`
        : `${Math.floor(m / 1440)} 天前`;
  }

  function matches(c: ConnItem): boolean {
    const f = state.f;
    if (f === "bad" && !c.err) return false;
    if (f === "timeout" && c.err !== "timeout") return false;
    if (f === "auth" && c.err !== "auth") return false;
    if (f === "online" && !c.on) return false;
    if (f === "tunnel" && c.src === "local") return false;
    if (f === "local" && c.src !== "local") return false;
    if (f in TY && c.t !== f) return false;
    if (state.q) {
      const k = state.q.toLowerCase();
      const hay = `${c.n} ${c.h} ${c.src} ${c.tags.join(" ")}`.toLowerCase();
      if (!hay.includes(k)) return false;
    }
    return true;
  }

  function sorted(list: ConnItem[]): ConnItem[] {
    const s = state.sort;
    return list
      .slice()
      .sort((x, y) =>
        s === "name"
          ? x.n.localeCompare(y.n)
          : s === "lat"
            ? (x.ms || 9999) - (y.ms || 9999)
            : x.last - y.last,
      );
  }

  function tile(c: ConnItem, cls?: string): string {
    const t = TY[c.t];
    return `<span class="tile ${cls === undefined ? "sm" : cls}" style="background:${t.c}"><svg class="ic"><use href="#${t.ic}"/></svg></span>`;
  }

  function srcHTML(c: ConnItem): string {
    return c.src === "local"
      ? '<span class="lsrc"><svg class="ic sm"><use href="#i-link"/></svg><span class="tx">本地直连</span></span>'
      : `<span class="lsrc"><svg class="ic sm" style="color:var(--p-ssh)"><use href="#i-tunnel"/></svg><span class="tx">${c.src} 隧道</span></span>`;
  }

  function rowHTML(c: ConnItem): string {
    const t = TY[c.t];
    const sel = state.sel.includes(c.n);
    return (
      `<div class="lrow${sel ? " is-sel" : ""}${c.err ? " is-bad" : ""}" data-n="${c.n}">` +
      `<span class="ck"><svg class="ic sm"><use href="#i-check"/></svg></span>` +
      tile(c) +
      `<span class="nm">${c.star ? '<svg class="ic sm star"><use href="#i-star"/></svg>' : ""}${c.n}</span>` +
      `<span class="mono">${t.n}</span>` +
      `<span class="mono">${c.h}:${t.port}</span>` +
      srcHTML(c) +
      `<span class="tags">${c.tags.map((g) => `<span class="tg">${g}</span>`).join("")}</span>` +
      statusHTML(c) +
      `<span class="tm">${ago(c.last)}</span>` +
      "</div>"
    );
  }

  function cardHTML(c: ConnItem): string {
    const t = TY[c.t];
    return (
      `<div class="card${c.err ? " is-bad" : ""}" data-n="${c.n}">` +
      `<div class="card-top">${tile(c, "")}<div><div class="card-name">${c.n}</div><div class="card-host">${c.h}:${t.port}</div></div>` +
      `<span class="spacer"></span><span class="chip ${c.err ? "" : c.on ? "ok" : ""}">${
        c.err
          ? `<span class="dot" style="background:var(--danger)"></span>${ERR_TXT[c.err]}`
          : c.on
            ? `<span class="dot ok"></span>${c.ms} ms`
            : '<span class="dot off"></span>离线'
      }</span></div>` +
      `<div class="card-desc">${t.n} · ${c.src === "local" ? "本地直连" : `经 ${c.src} 隧道`} · ${c.tags.join(" / ")}</div>` +
      "</div>"
    );
  }

  function pinnedList(): ConnItem[] {
    return conns.filter((c) => c.star && !c.err);
  }

  function pinCollapsed(): boolean {
    const filtering = state.f !== "all" || !!state.q;
    if (state.pinManual !== null) return state.pinManual;
    return filtering;
  }

  function renderPinned(): void {
    const list = pinnedList();
    const collapsed = pinCollapsed();
    const block = $req("#pinnedBlock");
    block.classList.toggle("is-collapsed", collapsed);
    pinnedEl.innerHTML = list.map(cardHTML).join("");
    pinChipsEl.innerHTML = list
      .map((c) => `<button class="pinchip" data-n="${c.n}">${tile(c)}${c.n}</button>`)
      .join("");
    const filtering = state.f !== "all" || !!state.q;
    $req("#pinNote").textContent = `固定 ${list.length} 个，不随分组折叠；异常连接会自动移出`;
    $req("#pinHint").textContent = collapsed
      ? filtering
        ? "筛选中已折叠 · 点标题展开"
        : "已折叠 · 点标题展开"
      : "";
  }

  function renderGroups(): void {
    let html = "";
    ENVS.forEach((e) => {
      const all = conns.filter((c) => c.g === e.k);
      const list = sorted(all.filter(matches));
      const filtering = state.f !== "all" || !!state.q;
      if (filtering && !list.length) return;
      const on = list.filter((c) => c.on).length;
      const tun = list.filter((c) => c.src !== "local").length;
      const isOpen = (filtering || !!state.open[e.k]) && list.length > 0;
      const shown = state.full[e.k] ? list : list.slice(0, 8);
      html +=
        `<div class="gwrap${isOpen ? " is-open" : ""}">` +
        `<button class="ghead" data-g="${e.k}"><svg class="ic sm chev"><use href="#i-chevd"/></svg>` +
        `<span class="gname">${e.n}</span><span class="gcount">${list.length}</span>` +
        `<span class="gmeta">${on} 在线 · ${tun} 经隧道</span><span class="spacer"></span>` +
        `<span class="gact">${isOpen ? "收起" : "展开"}</span></button>` +
        '<div class="gbody">';
      if (!list.length) {
        html += '<div class="note" style="padding:18px">没有匹配的连接</div>';
      } else if (state.view === "list") {
        html +=
          '<div class="lhead"><span></span><span></span><span>名称</span><span>类型</span><span>地址</span><span>来源</span><span>标签</span><span>延迟</span><span style="text-align:right">最近使用</span></div>' +
          shown.map(rowHTML).join("") +
          (shown.length < list.length
            ? `<button class="lmore" data-g="${e.k}">显示全部 ${list.length} 个（当前只渲染 ${shown.length} 行）</button>`
            : "");
      } else {
        html +=
          `<div class="gcards">${shown.map(cardHTML).join("")}</div>` +
          (shown.length < list.length
            ? `<button class="lmore" data-g="${e.k}">显示全部 ${list.length} 个</button>`
            : "");
      }
      html += "</div></div>";
    });
    groupsEl.innerHTML = html;
  }

  function renderStats(): void {
    const total = conns.length;
    const on = conns.filter((c) => c.on).length;
    const tun = conns.filter((c) => c.src !== "local").length;
    const vis = conns.filter(matches).length;
    $req("#statLine").textContent = `${total} 个连接 · ${on} 在线 · ${tun} 经 SSH 隧道 · 环境 prod`;
    $req("#nAll").textContent = String(total);
    const badAll = conns.filter((c) => c.err);
    const nT = badAll.filter((c) => c.err === "timeout").length;
    const nA = badAll.filter((c) => c.err === "auth").length;
    $req("#nBad").textContent = String(badAll.length);
    $req("#nTimeout").textContent = String(nT);
    $req("#nAuth").textContent = String(nA);
    $req("#allNote").textContent = `按环境分组，默认折叠；展开后每组先渲染 8 行（当前筛选命中 ${vis} 个）`;
  }

  function renderAlert(): void {
    const bad = conns.filter((c) => c.err);
    const nT = bad.filter((c) => c.err === "timeout").length;
    const nA = bad.filter((c) => c.err === "auth").length;
    const starBad = conns.filter((c) => c.star && c.err).length;
    const bar = $req("#alertbar");
    const isBad = state.f === "bad" || state.f === "timeout" || state.f === "auth";
    bar.classList.toggle("is-none", bad.length === 0);
    bar.classList.toggle("is-on", isBad);
    if (isBad) {
      const label =
        state.f === "bad" ? "全部异常" : state.f === "timeout" ? "超时" : "认证失败";
      const n =
        state.f === "bad" ? bad.length : state.f === "timeout" ? nT : nA;
      $req("#alertHd").textContent = `正在显示「${label}」· ${n} 个连接`;
      $req("#alertNote").textContent =
        state.f === "bad" && starBad
          ? `其中 ${starBad} 个是置顶连接，已移出置顶区`
          : "";
      $req("#alertView").textContent = "显示全部连接";
    } else {
      $req("#alertHd").textContent = `${bad.length} 个连接异常`;
      $req("#alertNote").textContent = starBad
        ? `其中 ${starBad} 个是置顶连接，已移出置顶区`
        : "";
      $req("#alertView").textContent = "查看异常";
    }
    $$<HTMLElement>("#alertbar .sub").forEach((b) => {
      b.classList.toggle("is-on", b.dataset.bad === state.f);
    });
  }

  function renderBatch(): void {
    const n = state.sel.length;
    $req("#batch").classList.toggle("is-on", n > 0);
    $req("#batchN").textContent = `已选 ${n} 个连接`;
  }

  function renderAll(): void {
    renderPinned();
    renderGroups();
    renderStats();
    renderAlert();
    renderBatch();
  }

  function toggleSel(name: string): void {
    const i = state.sel.indexOf(name);
    if (i > -1) state.sel.splice(i, 1);
    else state.sel.push(name);
    renderGroups();
    renderBatch();
  }

  function isBadFilter(): boolean {
    return state.f === "bad" || state.f === "timeout" || state.f === "auth";
  }

  function setFilter(f: ConnFilterId): void {
    state.f = f;
    state.pinManual = null;
    const sub = f === "timeout" || f === "auth";
    $$<HTMLElement>("#filters .fchip").forEach((b) => {
      b.classList.toggle(
        "is-on",
        b.dataset.f === f || (sub && b.dataset.f === "bad"),
      );
    });
    renderAll();
  }

  /* ---------- 专注视图 & 执行反馈 ---------- */
  function bindRows(): void {
    $$<HTMLElement>("#rbody tr").forEach((tr) => {
      tr.addEventListener("click", () => {
        $$<HTMLElement>("#rbody tr").forEach((x) => x.classList.remove("is-sel"));
        tr.classList.add("is-sel");
        inspEl.classList.add("is-on");
      });
    });
  }

  function setRun(
    runState: RunState,
    opt: { rows?: number; ms?: number; clock?: string } = {},
  ): void {
    const el = $req("#runstat");
    const st = el.querySelector<HTMLElement>(".st");
    if (st) {
      st.className = `st ${runState}`;
      st.innerHTML = `<i></i>${runState === "ok" ? "成功" : runState === "run" ? "运行中" : "失败"}`;
    }
    $req("#rsRows").textContent =
      runState === "run"
        ? "—"
        : String(opt.rows !== undefined ? opt.rows : rs.rows);
    $req("#rsRowsLab").textContent = runState === "fail" ? "影响" : "返回";
    $req("#rsTime").textContent =
      runState === "run" ? "—" : String(opt.ms !== undefined ? opt.ms : rs.ms);
    $req("#rsLat").textContent = String(rs.lat);
    $req("#rsClock").textContent = opt.clock || rs.clock;
    $req("#runbar").classList.toggle("is-on", runState === "run");

    const p = PROTO[curProto];
    if (runState === "fail") {
      rbodyEl.innerHTML =
        '<div class="errbox">' +
        '<div class="err-t">ERROR 1290 (HY000): The MySQL server is running with the --read-only option so it cannot execute this statement</div>' +
        '<div class="err-m">由只读副本拒绝 · 把语句改成查询，或在连接设置里换一个读写连接</div>' +
        "</div>";
    } else if (runState === "ok" && rbodyEl.dataset.state === "fail") {
      rbodyEl.innerHTML = p.result();
      bindRows();
    }
    rbodyEl.dataset.state = runState;
  }

  function runQuery(fail = false): void {
    if (runTimer !== undefined) clearTimeout(runTimer);
    setRun("run", { clock: clockNow() });
    runTimer = setTimeout(() => {
      if (fail) {
        rs.ms = 3;
        rs.clock = clockNow();
        setRun("fail", { rows: 0, ms: 3, clock: rs.clock });
        return;
      }
      rs.ms = 6 + Math.floor(Math.random() * 22);
      rs.clock = clockNow();
      setRun("ok", { ms: rs.ms, rows: rs.rows, clock: rs.clock });
    }, 640);
  }

  function renderFocus(): void {
    const p = PROTO[curProto];
    const readOnly = curTunnel;
    $req("#navTitle").textContent = p.navTitle;
    const navListEl = $req("#navList");
    navListEl.innerHTML = p.nav
      .map(
        (n, i) =>
          `<div class="sitem${i === p.on ? " is-on" : ""}"><svg class="ic sm"><use href="#${
            curProto === "redis" ? "i-key" : curProto === "es" ? "i-es" : "i-table"
          }"/></svg>${n[0]}<span class="c">${n[1]}</span></div>`,
      )
      .join("");
    $$<HTMLElement>("#navList .sitem").forEach((item) => {
      item.addEventListener("click", () => {
        $$<HTMLElement>("#navList .sitem").forEach((x) =>
          x.classList.remove("is-on"),
        );
        item.classList.add("is-on");
      });
    });

    $req("#editorTitle").textContent = p.editorTitle;
    $req("#editorMeta").textContent =
      curName + (curTunnel ? " · 经隧道" : " · 本地直连") + " · " + (readOnly ? "只读" : "读写");
    $req("#roBar").classList.toggle("is-off", !readOnly);
    $req("#roWords").innerHTML = p.ro;
    $req("#rsUnit").textContent = p.unit;

    const e = p.editor();
    if (!curTunnel && curProto === "db") {
      e.lines[0] = '<span class="c">-- 本地直连 · 读写</span>';
    }
    $req("#editor").innerHTML =
      `<div class="ln">${e.lines.map((_, i) => i + 1).join("<br>")}</div>` +
      `<div class="code">${e.lines.join("\n")}</div>`;

    rbodyEl.innerHTML = p.result();
    rbodyEl.dataset.state = "ok";
    rs.rows = RS_ROWS[curProto] || 128;
    setRun("ok", { rows: rs.rows, ms: rs.ms, clock: rs.clock });

    $req("#inspBody").innerHTML =
      '<div><div class="sec-t">字段</div>' +
      p
        .insp()
        .map((r) => `<div class="kv"><span>${r[0]}</span><span class="mono">${r[1]}</span></div>`)
        .join("") +
      "</div>" +
      '<div><div class="sec-t">连接</div>' +
      `<div class="kv"><span>来源</span><span>${curTunnel ? "bastion 隧道" : "本地直连"}</span></div>` +
      '<div class="kv"><span>环境</span><span>prod</span></div>' +
      `<div class="kv"><span>权限</span><span>${readOnly ? "只读" : "读写"}</span></div></div>`;

    $req("#crumbName").textContent = curName;
    $req<HTMLElement>("#crumbTunnel").style.display = curTunnel ? "" : "none";
    bindRows();
  }

  function openProto(proto: ProtoId, name: string, tunnel: boolean): void {
    curProto = proto;
    curName = name;
    curTunnel = tunnel;
    opts.setWs("data");
    $$<HTMLElement>("[data-dview]").forEach((v) =>
      v.classList.toggle("is-on", v.dataset.dview === "focus"),
    );
    renderFocus();
  }

  /* ---------- 新建数据连接对话框 ---------- */
  function renderFields(): void {
    const t = TYPES[curT];
    $req("#fields").innerHTML = t.fields
      .map(
        (f) =>
          `<div class="field"><div class="fl">${f[1]}</div><div class="inp filled">${f[2]}</div></div>`,
      )
      .join("");
  }

  function setSrc(src: ConnSourceMode): void {
    curSrc = src;
    $$<HTMLElement>("#dlgMask .src").forEach((s) =>
      s.classList.toggle("is-on", s.dataset.src === src),
    );
    $req<HTMLElement>("#sshBlock").style.display = src === "ssh" ? "" : "none";
    $req("#hostHint").textContent =
      src === "ssh"
        ? "目标地址填写跳板机内网可达的地址"
        : "目标地址填写本机可直接访问的地址";
    if (src === "local") {
      const t = TYPES[curT];
      $req("#fields").innerHTML = t.fields
        .map((f) => {
          const v = f[0] === "host" ? "127.0.0.1" : f[2];
          return `<div class="field"><div class="fl">${f[1]}</div><div class="inp filled">${v}</div></div>`;
        })
        .join("");
    } else {
      renderFields();
    }
  }

  function setType(t: ConnTypeId): void {
    curT = t;
    $$<HTMLElement>(".ty").forEach((x) => x.classList.toggle("is-on", x.dataset.t === t));
    setSrc(curSrc);
  }

  function openDlg(src?: ConnSourceMode): void {
    dlgMask.classList.add("is-on");
    setSrc(src ?? "ssh");
  }

  function closeDlg(): void {
    dlgMask.classList.remove("is-on");
  }

  function setSteps(n: number, ok: boolean): void {
    $$<HTMLElement>("#steps .step").forEach((s, i) => {
      s.classList.toggle("is-on", i === n - 1);
      s.classList.toggle("done", i < n - 1 || (ok && i === n - 1));
    });
  }

  function verify(fail: boolean): void {
    const v = $req("#verify");
    v.classList.remove("ok", "fail");
    if (fail) {
      v.classList.add("fail");
      $req("#vmsg").textContent = "隧道建立失败：bastion 无响应（10 秒）";
      setSteps(3, false);
      return;
    }
    const t = TYPES[curT];
    v.classList.add("ok");
    $req("#vmsg").textContent =
      `连接成功 · ${curSrc === "ssh" ? `经 ${curHost} 隧道` : "本地直连"} · 12 ms · ${t.name}`;
    setSteps(3, true);
  }

  /* ---------- 数据工作台内搜索（⌘K） ---------- */
  function renderPal(kw: string): void {
    const k = kw.trim().toLowerCase();
    const list = PAL.filter(
      (i) => !k || i.n.toLowerCase().includes(k) || i.h.toLowerCase().includes(k),
    );
    if (!list.length) {
      palList.innerHTML = '<div class="pal-empty">没有匹配项</div>';
      return;
    }
    let html = "";
    let last = "";
    list.forEach((i) => {
      if (i.g !== last) {
        html += `<div class="pal-sec">${i.g}</div>`;
        last = i.g;
      }
      html += `<div class="pal-item" data-p="${i.p}" data-n="${i.n}" data-t="${i.t}">${i.n}<span class="hint">${i.h}</span></div>`;
    });
    palList.innerHTML = html;
    $$<HTMLElement>("#palList .pal-item").forEach((el) => {
      el.addEventListener("click", () => {
        const nm = el.dataset.n ?? "";
        const target = PAL.find((x) => x.n === nm);
        palMask.classList.remove("is-on");
        if (target) {
          openProto(
            target.p,
            target.g === "连接" ? nm : target.h.split(" · ")[0],
            el.dataset.t === "1",
          );
        }
      });
    });
  }

  function openPal(): void {
    palMask.classList.add("is-on");
    renderPal("");
    palInput.value = "";
    setTimeout(() => palInput.focus(), 30);
  }

  function closePal(): void {
    palMask.classList.remove("is-on");
  }

  /* ---------- 事件绑定 ---------- */
  $req("#backHome").addEventListener("click", () => {
    $$<HTMLElement>("[data-dview]").forEach((v) =>
      v.classList.toggle("is-on", v.dataset.dview === "home"),
    );
  });
  $req("#toggleNav").addEventListener("click", () => {
    $req("#dataSide").classList.toggle("is-off");
  });
  $req("#inspClose").addEventListener("click", () => {
    inspEl.classList.remove("is-on");
  });
  $$<HTMLElement>("#resSeg button").forEach((b) => {
    b.addEventListener("click", () => {
      $$<HTMLElement>("#resSeg button").forEach((x) => x.classList.remove("is-on"));
      b.classList.add("is-on");
    });
  });

  $req("#runBtn").addEventListener("click", () => runQuery(false));
  $req("#roSwitch").addEventListener("click", () => {
    curTunnel = false;
    renderFocus();
  });

  $$<HTMLElement>("#dlgMask .src").forEach((s) => {
    s.addEventListener("click", () => {
      if (s.dataset.src === "ssh" || s.dataset.src === "local") {
        setSrc(s.dataset.src);
      }
    });
  });
  $$<HTMLElement>(".ty").forEach((b) => {
    b.addEventListener("click", () => {
      if (b.dataset.t && b.dataset.t in TYPES) {
        setType(b.dataset.t as ConnTypeId);
      }
    });
  });
  $$<HTMLElement>(".host").forEach((h) => {
    h.addEventListener("click", () => {
      $$<HTMLElement>(".host").forEach((x) => x.classList.remove("is-on"));
      h.classList.add("is-on");
      curHost = h.dataset.host ?? "bastion";
    });
  });
  $req("#advT").addEventListener("click", () => {
    $req("#adv").classList.toggle("is-open");
  });

  $("#newConn")?.addEventListener("click", () => openDlg("ssh"));
  $req("#dlgClose").addEventListener("click", closeDlg);
  dlgMask.addEventListener("click", (e: MouseEvent) => {
    if ((e.target as HTMLElement | null)?.id === "dlgMask") closeDlg();
  });
  $req("#testBtn").addEventListener("click", () => verify(curHost === "build"));
  $req("#saveBtn").addEventListener("click", () => verify(false));

  $req("#openCmd2").addEventListener("click", openPal);
  palInput.addEventListener("input", () => renderPal(palInput.value));
  palMask.addEventListener("click", (e: MouseEvent) => {
    if ((e.target as HTMLElement | null)?.id === "palMask") closePal();
  });

  $req("#alertView").addEventListener("click", () => {
    setFilter(isBadFilter() ? "all" : "bad");
  });
  $$<HTMLElement>("#alertbar .sub").forEach((b) => {
    b.addEventListener("click", () => {
      const badKind = b.dataset.bad as "timeout" | "auth";
      setFilter(state.f === badKind ? "bad" : badKind);
    });
  });
  $req("#alertRetry").addEventListener("click", () => {
    const n = conns.filter((c) => c.err).length;
    if (!n) return;
    toast(`正在重试 ${n} 个连接…`);
    setTimeout(() => {
      let ok = 0;
      conns.forEach((c) => {
        if (c.err === "timeout") {
          c.err = null;
          c.on = true;
          c.ms = 8 + ((c.n.length * 3) % 40);
          ok++;
        }
      });
      const left = conns.filter((c) => c.err).length;
      toast(
        left
          ? `重试完成 · ${ok} 个已恢复 · ${left} 个认证失败需更新凭证`
          : `重试完成 · ${ok} 个已恢复`,
      );
      if (isBadFilter() && !left) setFilter("all");
      else renderAll();
    }, 1300);
  });

  $req("#pinToggle").addEventListener("click", () => {
    state.pinManual = !pinCollapsed();
    renderPinned();
  });
  pinChipsEl.addEventListener("click", (e: MouseEvent) => {
    const chip = (e.target as HTMLElement | null)?.closest<HTMLElement>(".pinchip");
    if (!chip?.dataset.n) return;
    const c = conns.find((x) => x.n === chip.dataset.n);
    if (c) openProto(TY[c.t].proto, c.n, c.src !== "local");
  });

  groupsEl.addEventListener("click", (e: MouseEvent) => {
    const target = e.target as HTMLElement | null;
    if (!target) return;
    const head = target.closest<HTMLElement>(".ghead");
    if (head?.dataset.g) {
      state.open[head.dataset.g] = !state.open[head.dataset.g];
      renderGroups();
      return;
    }
    const more = target.closest<HTMLElement>(".lmore");
    if (more?.dataset.g) {
      state.full[more.dataset.g] = true;
      renderGroups();
      return;
    }
    const ck = target.closest(".ck");
    const row = target.closest<HTMLElement>(".lrow");
    if (ck && row?.dataset.n) {
      toggleSel(row.dataset.n);
      return;
    }
    const card = target.closest<HTMLElement>(".card[data-n]");
    if (card?.dataset.n) {
      const c = conns.find((x) => x.n === card.dataset.n);
      if (c) openProto(TY[c.t].proto, c.n, c.src !== "local");
      return;
    }
    if (row?.dataset.n) {
      const c = conns.find((x) => x.n === row.dataset.n);
      if (c) openProto(TY[c.t].proto, c.n, c.src !== "local");
    }
  });

  pinnedEl.addEventListener("click", (e: MouseEvent) => {
    const card = (e.target as HTMLElement | null)?.closest<HTMLElement>(".card[data-n]");
    if (card?.dataset.n) {
      const c = conns.find((x) => x.n === card.dataset.n);
      if (c) openProto(TY[c.t].proto, c.n, c.src !== "local");
    }
  });

  $$<HTMLElement>("#filters .fchip").forEach((b) => {
    b.addEventListener("click", () => {
      if (b.dataset.f) setFilter(b.dataset.f as ConnFilterId);
    });
  });

  qInput.addEventListener("input", () => {
    state.q = qInput.value;
    state.pinManual = null;
    renderAll();
  });

  $req<HTMLSelectElement>("#sorter").addEventListener("change", (e) => {
    state.sort = (e.target as HTMLSelectElement).value as SortKey;
    renderGroups();
  });

  $$<HTMLElement>("#viewSeg button").forEach((b) => {
    b.addEventListener("click", () => {
      $$<HTMLElement>("#viewSeg button").forEach((x) => x.classList.remove("is-on"));
      b.classList.add("is-on");
      state.view = (b.dataset.v as ViewMode) ?? "list";
      renderGroups();
    });
  });

  $req("#batchClear").addEventListener("click", () => {
    state.sel = [];
    renderGroups();
    renderBatch();
  });

  renderFields();
  renderAll();

  return {
    openProto,
    openDlg,
    closeDlg,
    openPal,
    closePal,
    closeInspector: () => inspEl.classList.remove("is-on"),
    toggleInspector: () => inspEl.classList.toggle("is-on"),
    runQuery,
    setRun,
    setFilter,
    setViewMode: (v: ViewMode) => {
      state.view = v;
      $$<HTMLElement>("#viewSeg button").forEach((b) =>
        b.classList.toggle("is-on", b.dataset.v === v),
      );
      renderGroups();
    },
    setOpenGroups: (keys: string[]) => {
      state.open = {};
      keys.forEach((g) => {
        state.open[g] = true;
      });
      renderGroups();
    },
    setSelected: (names: string[]) => {
      state.sel = names;
      renderGroups();
      renderBatch();
    },
    setSearch: (kw: string) => {
      state.q = kw;
      qInput.value = kw;
      state.pinManual = null;
      renderAll();
    },
    setPinManual: (collapsed: boolean) => {
      state.pinManual = collapsed;
      renderPinned();
    },
    openAdvanced: () => $req("#adv").classList.add("is-open"),
    openInspectorFirstRow: () => {
      inspEl.classList.add("is-on");
      const firstRow = $("#rbody tbody tr");
      firstRow?.classList.add("is-sel");
    },
  };
}
