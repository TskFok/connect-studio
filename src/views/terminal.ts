import { createMockHosts, HGRP } from "../data/mock";
import type { ConnSourceMode, WorkspaceId } from "../types";
import { $, $$, $req } from "../utils/dom";

export interface TerminalController {
  openHostModal: () => void;
  closeHostModal: () => void;
}

export function initTerminalWorkspace(opts: {
  setWs: (ws: WorkspaceId) => void;
  openNewConnDialog: (src: ConnSourceMode) => void;
}): TerminalController {
  const hostData = createMockHosts();
  const hstate: {
    open: Record<string, boolean>;
    full: Record<string, boolean>;
    cur: string;
  } = {
    open: { prod: true, staging: false, dev: false },
    full: {},
    cur: "bastion",
  };

  const hqInput = $req<HTMLInputElement>("#hq");
  const onlineOnlyBtn = $req("#onlineOnly");
  const hostListEl = $req("#hostList");
  const hostMask = $req("#hostMask");
  const hostVerifyEl = $req("#hostVerify");

  function renderHosts(): void {
    const k = (hqInput.value || "").toLowerCase();
    const only = onlineOnlyBtn.classList.contains("is-on");
    let html = "";

    HGRP.forEach(([groupKey, groupLabel]) => {
      const all = hostData.filter((h) => h.g === groupKey);
      const list = all.filter(
        (h) =>
          (!only || h.on) &&
          (!k || h.n.toLowerCase().includes(k) || h.a.includes(k)),
      );
      if (!list.length) return;
      const off = hstate.open[groupKey] === false;
      const shown = hstate.full[groupKey] || k || only ? list : list.slice(0, 6);
      html +=
        `<div class="hgrp${off ? " is-off" : ""}" data-g="${groupKey}"><svg class="ic sm chev"><use href="#i-chevd"/></svg>${groupLabel}<span class="n">${list.length}</span></div>` +
        `<div class="hitems">` +
        shown
          .map(
            (h) =>
              `<div class="sitem${h.n === hstate.cur ? " is-on" : ""}" data-gen="1" data-host="${h.n}"><span class="dot ${h.on ? "ok" : "off"}"></span>` +
              `<div><div>${h.n}</div><div class="sub">${h.a}</div></div><span class="c">${h.on ? (h.s ? `${h.s} 会话` : "空闲") : "离线"}</span></div>`,
          )
          .join("") +
        (shown.length < list.length
          ? `<button class="hmore" data-g="${groupKey}">显示全部 ${list.length} 台</button>`
          : "") +
        "</div>";
    });

    hostListEl.innerHTML =
      html || '<div class="note" style="padding:14px">没有匹配的主机</div>';
  }

  hostListEl.addEventListener("click", (e: MouseEvent) => {
    const target = e.target as HTMLElement | null;
    if (!target) return;

    const grp = target.closest<HTMLElement>(".hgrp");
    if (grp?.dataset.g) {
      hstate.open[grp.dataset.g] = !hstate.open[grp.dataset.g];
      renderHosts();
      return;
    }

    const more = target.closest<HTMLElement>(".hmore");
    if (more?.dataset.g) {
      hstate.full[more.dataset.g] = true;
      renderHosts();
      return;
    }

    const item = target.closest<HTMLElement>(".sitem[data-host]");
    if (item?.dataset.host) {
      hstate.cur = item.dataset.host;
      const host = hostData.find((x) => x.n === hstate.cur);
      if (host) {
        const firstTab = $<HTMLElement>(".tabsbar .tab");
        if (firstTab && firstTab.childNodes[1]) {
          firstTab.childNodes[1].nodeValue = `${host.n} · shell`;
        }
        const termEl = $<HTMLElement>(".term");
        if (termEl) {
          termEl.innerHTML =
            `<span class="dim">${host.on ? `Connected to ${host.n} (${host.a}) · 11 ms` : `${host.n} 当前离线，最近一次连接 2 天前`}</span>\n` +
            `<span class="pr">ushopal@${host.n}</span>:<span class="pth">~</span>$ <span class="cur"></span>`;
        }
      }
      renderHosts();
    }
  });

  // Tab switching in terminal tabsbar (UI shell interaction)
  $$<HTMLElement>(".tabsbar .tab").forEach((tab) => {
    tab.addEventListener("click", () => {
      $$<HTMLElement>(".tabsbar .tab").forEach((t) => t.classList.remove("is-on"));
      tab.classList.add("is-on");
    });
  });

  hqInput.addEventListener("input", renderHosts);
  onlineOnlyBtn.addEventListener("click", () => {
    onlineOnlyBtn.classList.toggle("is-on");
    renderHosts();
  });

  $req("#deriveBtn").addEventListener("click", () => {
    opts.setWs("data");
    opts.openNewConnDialog("ssh");
  });

  // Add SSH Host modal
  function openHostModal(): void {
    hostMask.classList.add("is-on");
  }

  function closeHostModal(): void {
    hostMask.classList.remove("is-on");
  }

  $req("#addHost").addEventListener("click", openHostModal);
  $req("#hostClose").addEventListener("click", closeHostModal);
  hostMask.addEventListener("click", (e: MouseEvent) => {
    if ((e.target as HTMLElement | null)?.id === "hostMask") {
      closeHostModal();
    }
  });

  $$<HTMLElement>("#hostMask .src").forEach((btn) => {
    btn.addEventListener("click", () => {
      $$<HTMLElement>("#hostMask .src").forEach((x) => x.classList.remove("is-on"));
      btn.classList.add("is-on");
    });
  });

  function hostVerify(): void {
    hostVerifyEl.classList.remove("ok", "fail");
    hostVerifyEl.classList.add("ok");
    const msg = hostVerifyEl.querySelector(".msg");
    if (msg) {
      msg.textContent = "连接成功 · jump-02 · 11 ms · 已可在新建数据连接中选择";
    }
  }

  $req("#hostTest").addEventListener("click", hostVerify);
  $req("#hostSave").addEventListener("click", hostVerify);

  renderHosts();

  return {
    openHostModal,
    closeHostModal,
  };
}
