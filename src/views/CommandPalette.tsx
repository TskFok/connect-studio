import { Fragment, useEffect, useRef } from "react";
import { WORKSPACES } from "./registry";
import { useShell, useShellState } from "./shell";
import { ShellIcon } from "./ShellIcon";

/** 跨工作台搜索连接的面板（⌘K）。 */
export function CommandPalette() {
  const shell = useShell();
  const search = useShellState((state) => state.search);
  const isOpen = search !== null;
  const input = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!isOpen) return;
    const timer = setTimeout(() => input.current?.focus(), 30);
    return () => clearTimeout(timer);
  }, [isOpen]);

  return (
    <div
      className={isOpen ? "mask is-on" : "mask"}
      id="palMask"
      onClick={(event) => {
        if (event.target === event.currentTarget) shell.setSearch(null);
      }}
    >
      <div className="palette">
        <div className="pal-in">
          <ShellIcon name="search" />
          <input
            ref={input}
            id="palInput"
            aria-label="搜索连接"
            placeholder="搜索数据库、Redis、Elasticsearch 连接"
            value={search ?? ""}
            onChange={(event) => shell.setSearch(event.target.value)}
          />
        </div>
        <div id="palList">{isOpen && <Results search={search} />}</div>
        <div className="pal-foot">
          <span id="palFootScope">搜索数据库、Redis 与 Elasticsearch</span>
          <span>终端与接口请在各自工作台内查找</span>
          <span className="spacer" />
          <span className="kbd">Esc</span>
        </div>
      </div>
    </div>
  );
}

function Results({ search }: { search: string }) {
  const shell = useShell();
  const connections = useShellState((state) => state.connections);
  const keyword = search.trim().toLowerCase();
  const items = WORKSPACES
    .flatMap(({ id }) => connections[id] ?? [])
    .filter(({ name, hint }) => !keyword || name.toLowerCase().includes(keyword) || hint.toLowerCase().includes(keyword));
  if (!items.length) return <div className="pal-empty">没有匹配项</div>;
  return items.map(({ group, name, hint, workspace, connectionId }, index) => (
    <Fragment key={`${workspace}:${connectionId}`}>
      {group !== items[index - 1]?.group && <div className="pal-sec">{group}</div>}
      <div
        className="pal-item"
        data-workspace={workspace}
        data-connection-id={connectionId}
        onClick={() => {
          shell.setSearch(null);
          shell.openConnection(workspace, connectionId);
        }}
      >
        {name}
        <span className="hint">{hint}</span>
      </div>
    </Fragment>
  ));
}
